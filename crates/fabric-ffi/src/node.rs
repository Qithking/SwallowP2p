//! 节点生命周期 + 事件泵 + 查询双轨 + 组协议 client（批次 0，FR-BIND-08）
//!
//! - 生命周期：ffi_node_new / ffi_node_shutdown（shutdown 返回后回调不再触发）
//! - 事件泵：node_new 后常驻，NodeEvent 逐条 JSON 推 cbs.event_fn（select 停机通知双路退出）
//! - 查询双轨：高频显式函数（JSON 进出）+ ffi_call_json 低频分发（保持 facade 权威）
//! - 异步动作：dial / wait_connected / wait_verified / 组协议 client，统一 block_on + timeout

use std::ffi::{c_char, c_void, CString};
use std::sync::Arc;

use fabric::{
    group_leave, group_register, group_revoke, group_snapshot, ConnState, FabricNode, NodeConfig,
    NodeEvent, Registry,
};
use serde_json::json;

use crate::error::{
    boundary, fabric_err, set_last_error, FFI_ERR_BAD_ARGS, FFI_ERR_BAD_HANDLE, FFI_ERR_TIMEOUT,
    FFI_OK,
};
use crate::handle::{Entry, NodeEntry, HANDLES};
use crate::runtime;
use crate::util::{
    json_out, json_out_res, read_json, read_str, spawn_cbs_pump, timeout_or_default, u64_out,
    with_node, with_node_r, write_cstr, UdPtr,
};

// ---------- 节点句柄辅助 ----------

// ---------- 回调与事件泵 ----------

/// 节点回调集（fabric.h `ffi_node_callbacks` 镜像；repr(C) ABI 锚定，后续批次仅尾部追加字段）
#[repr(C)]
#[derive(Clone, Copy)]
pub struct NodeCbs {
    /// 事件回调：NodeEvent JSON。指针参数仅回调期内有效，须在回调内拷贝；
    /// 回调在基座 runtime 线程执行，须快速返回（FR-BIND-08 约定）
    pub event_fn: Option<unsafe extern "C" fn(ud: *mut c_void, event_json: *const c_char)>,
}

// unsafe fn 指针无自动 Send/Sync：跨线程注册的安全性由上层按 FR-BIND-08 约定自保证
unsafe impl Send for NodeCbs {}
unsafe impl Sync for NodeCbs {}

// UdPtr（回调 ud 指针 Send 包装）已抽至 util（批次 1，session/converter/cast 共用）

/// 事件泵常驻任务：NodeEvent 逐条序列化推回调；停机通知（Notify）与通道关闭双路退出
fn spawn_event_pump(
    rx: tokio::sync::mpsc::Receiver<NodeEvent>,
    cbs: NodeCbs,
    ud: UdPtr,
    stop: Arc<tokio::sync::Notify>,
) -> tokio::task::JoinHandle<()> {
    spawn_cbs_pump(rx, stop, move |ev| {
        let Ok(json) = serde_json::to_string(&ev) else { return true };
        let Ok(cjson) = CString::new(json) else { return true };
        if let Some(f) = cbs.event_fn {
            // 单条回调 panic 已拦截，不阻断泵（违规事件不丢账）
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
                f(ud.ptr(), cjson.as_ptr())
            }));
        }
        true
    })
}

// ---------- 版本 / 生命周期 ----------

/// 版本串（纯文本非 JSON："fabric-ffi v<pkg> abi=<N>"；buf=NULL 返回所需字节数）
#[no_mangle]
pub extern "C" fn ffi_version(buf: *mut c_char, cap: usize) -> i32 {
    boundary(|| {
        write_cstr(&format!("fabric-ffi v{} abi={}", fabric::VERSION, crate::ABI_VERSION), buf, cap)
    })
}

/// 创建节点并常驻事件泵。
/// cfg_json = NodeConfig JSON（NULL = 全缺省；移动端经此注入沙箱 key_file/ipc_sock）；
/// registry = 注册表句柄（0 = 内建注册表）；gate 恒走缺省 AuthAllowGate（FR-GATE-06）。
/// 成功经 out 交出节点句柄。
#[no_mangle]
pub extern "C" fn ffi_node_new(
    cfg_json: *const c_char,
    registry: u64,
    cbs: NodeCbs,
    ud: *mut c_void,
    out: *mut u64,
) -> i32 {
    boundary(|| {
        // 先查后插：out=NULL 提前拒绝，防止节点+事件泵先入句柄表整组泄漏
        if out.is_null() {
            return FFI_ERR_BAD_ARGS;
        }
        let cfg = if cfg_json.is_null() {
            NodeConfig::default()
        } else {
            match read_json::<NodeConfig>(cfg_json) {
                Ok(c) => c,
                Err(code) => return code,
            }
        };
        let reg = if registry == 0 {
            Registry::builtin()
        } else {
            match HANDLES.take_registry(registry) {
                Some(r) => r,
                None => return FFI_ERR_BAD_HANDLE,
            }
        };
        // FabricNode::new 内部 tokio::spawn（事件循环/子流接受/IPC）→ 须在 runtime 上下文构造
        let (node, rx) = match runtime().block_on(async { FabricNode::new(cfg, None, reg) }) {
            Ok(v) => v,
            Err(e) => return fabric_err(e),
        };
        let stop = Arc::new(tokio::sync::Notify::new());
        let pump = spawn_event_pump(rx, cbs, UdPtr(ud), stop.clone());
        let h = HANDLES.insert(Entry::Node(NodeEntry { node, stop, pump: std::sync::Mutex::new(Some(pump)) }));
        unsafe { *out = h };
        FFI_OK
    })
}

/// 优雅停机并释放节点句柄（FR-SRV-03）：通知泵停机 → 节点停收/逐会话 CLOSE → 等泵退出。
/// 返回后该节点注册的回调不再触发；句柄失效（复用 = BAD_HANDLE）。
#[no_mangle]
pub extern "C" fn ffi_node_shutdown(h: u64) -> i32 {
    boundary(|| {
        let Some(entry) = HANDLES.node_entry(h) else { return FFI_ERR_BAD_HANDLE };
        // 先通知泵（notify_one permit 存储语义：泵 tick 处理中的通知不丢失，必达停机；
        // 防泵阻塞在 recv 使 join 永挂），再停机，最后等泵退出
        entry.stop.notify_one();
        let r = runtime().block_on(entry.node.shutdown());
        let pump = entry.pump.lock().expect("poisoned").take();
        if let Some(p) = pump {
            // JoinHandle await 返回 Result：泵 panic 时不向上传播（事件回调已逐条 catch_unwind）
            let _ = runtime().block_on(p);
        }
        match r {
            Ok(()) => FFI_OK,
            Err(e) => fabric_err(e),
        }
    })
}

/// 创建注册表句柄：builtin != 0 = 内建注册表（tcp/udp/uds/socks/mqtt/cast，PF 6.1）
#[no_mangle]
pub extern "C" fn ffi_registry_new(builtin: i32, out: *mut u64) -> i32 {
    boundary(|| {
        if out.is_null() {
            return FFI_ERR_BAD_ARGS;
        }
        let reg = if builtin != 0 { Registry::builtin() } else { Registry::new() };
        unsafe { *out = HANDLES.insert(Entry::Registry(reg)) };
        FFI_OK
    })
}

/// 创建注册表（内建转换器不含 StreamCast；供绑定层自行注册 cast converter）。
/// builtin=2 → Registry::builtin_no_cast()（tcp/udp/uds/serial/socks/mqtt，不含 cast）；
/// 其他值同 ffi_registry_new。
#[no_mangle]
pub extern "C" fn ffi_registry_new_no_cast(out: *mut u64) -> i32 {
    boundary(|| {
        if out.is_null() {
            return FFI_ERR_BAD_ARGS;
        }
        let reg = Registry::builtin_no_cast();
        unsafe { *out = HANDLES.insert(Entry::Registry(reg)) };
        FFI_OK
    })
}

/// 释放未消费的注册表句柄（node_new 成功消费后句柄自动移除，无需再调）
#[no_mangle]
pub extern "C" fn ffi_registry_free(h: u64) -> i32 {
    boundary(|| match HANDLES.remove(h) {
        Some(_) => FFI_OK,
        None => FFI_ERR_BAD_HANDLE,
    })
}

// ---------- 查询双轨：高频显式函数（JSON 进出） ----------

/// 状态快照（SharedState JSON；status --json 数据源）
#[no_mangle]
pub extern "C" fn ffi_status(h: u64, out: *mut c_char, cap: usize) -> i32 {
    boundary(|| match with_node(h, |n| n.state()) {
        Ok(v) => json_out(v, out, cap),
        Err(c) => c,
    })
}

/// 发现结果快照（map: peer → multiaddr 列表，LAN 地址排前）
#[no_mangle]
pub extern "C" fn ffi_known_peers(h: u64, out: *mut c_char, cap: usize) -> i32 {
    boundary(|| match with_node(h, |n| n.known_peers()) {
        Ok(v) => json_out(v, out, cap),
        Err(c) => c,
    })
}

/// 运行态对端视图（Vec<PeerView>；fabric peers / 设备页数据源）
#[no_mangle]
pub extern "C" fn ffi_peers_snapshot(h: u64, out: *mut c_char, cap: usize) -> i32 {
    boundary(|| match with_node(h, |n| n.peers_snapshot()) {
        Ok(v) => json_out(v, out, cap),
        Err(c) => c,
    })
}

/// 口令条目清单（Vec<TokenRecord>；不含哈希与明文）
#[no_mangle]
pub extern "C" fn ffi_token_list(h: u64, out: *mut c_char, cap: usize) -> i32 {
    boundary(|| match with_node(h, |n| n.token_list()) {
        Ok(v) => json_out(v, out, cap),
        Err(c) => c,
    })
}

/// 入参 DTO（批次 0 查询面；字段口径 = fabric.h 注释，上层 JSON 对拍）
#[derive(serde::Deserialize)]
struct InTokenCreate { name: String, ttl_secs: u64 }
#[derive(serde::Deserialize)]
struct InTokenFixed { name: String, plaintext: String }
#[derive(serde::Deserialize)]
struct InId { id: String }
#[derive(serde::Deserialize)]
struct InPeer { peer: String }
#[derive(serde::Deserialize)]
struct InAllow { peer: String, proto: String, #[serde(default = "default_star")] target: String }
#[derive(serde::Deserialize)]
struct InAllowAdd {
    peer: String,
    proto: String,
    #[serde(default = "default_star")]
    target: String,
    usage_ttl_secs: u64,
    share_ttl_secs: u64,
}
#[derive(serde::Deserialize)]
struct InCredential { short_id: String, addr: String, token: String, name: String }
#[derive(serde::Deserialize)]
struct InGroupGrant { proto: String, target: String, usage_ttl_secs: u64, share_ttl_secs: u64 }
#[derive(serde::Deserialize)]
struct InGroupRevoke { proto: String, target: String }
#[derive(serde::Deserialize)]
struct InShortId { short_id: String }

fn default_star() -> String {
    "*".into()
}

/// 签发临时口令（明文仅返回一次）→ {"record": TokenRecord, "plaintext": str}
#[no_mangle]
pub extern "C" fn ffi_token_create(h: u64, in_json: *const c_char, out: *mut c_char, cap: usize) -> i32 {
    boundary(|| {
        let a = match read_json::<InTokenCreate>(in_json) { Ok(v) => v, Err(c) => return c };
        match with_node(h, |n| n.token_create(&a.name, a.ttl_secs)) {
            Ok(r) => match r {
                Ok((record, plaintext)) => json_out(json!({"record": record, "plaintext": plaintext}), out, cap),
                Err(e) => fabric_err(e),
            },
            Err(c) => c,
        }
    })
}

/// 设置/轮换设备固定口令（永久有效，明文不回显）→ TokenRecord
#[no_mangle]
pub extern "C" fn ffi_token_fixed_set(h: u64, in_json: *const c_char, out: *mut c_char, cap: usize) -> i32 {
    boundary(|| {
        let a = match read_json::<InTokenFixed>(in_json) { Ok(v) => v, Err(c) => return c };
        match with_node(h, |n| n.token_fixed_set(&a.name, &a.plaintext)) {
            Ok(r) => json_out_res(r, out, cap),
            Err(c) => c,
        }
    })
}

/// 撤销口令（连带 grants 由基座处理）→ bool（撤销不存在 id = false）
#[no_mangle]
pub extern "C" fn ffi_token_revoke(h: u64, in_json: *const c_char, out: *mut c_char, cap: usize) -> i32 {
    boundary(|| {
        let a = match read_json::<InId>(in_json) { Ok(v) => v, Err(c) => return c };
        match with_node(h, |n| n.token_revoke(&a.id)) {
            Ok(r) => json_out_res(r, out, cap),
            Err(c) => c,
        }
    })
}

/// 手动触发过期口令连带撤销 → 被撤销对端 PeerId 列表
#[no_mangle]
pub extern "C" fn ffi_sweep_expired(h: u64, out: *mut c_char, cap: usize) -> i32 {
    boundary(|| match with_node(h, |n| n.sweep_expired_grants()) {
        Ok(v) => json_out(v, out, cap),
        Err(c) => c,
    })
}

/// 出站凭据登记（tunnel open --token 等价形态）
#[no_mangle]
pub extern "C" fn ffi_add_credential(h: u64, in_json: *const c_char) -> i32 {
    boundary(|| {
        let a = match read_json::<InCredential>(in_json) { Ok(v) => v, Err(c) => return c };
        match with_node(h, |n| {
            n.add_credential(&a.short_id, &a.addr, &a.token, &a.name);
            FFI_OK
        }) {
            Ok(c) => c,
            Err(c) => c,
        }
    })
}

/// allow 条目快照（读前重读 allow.toml，CLI 直写即时可见）
#[no_mangle]
pub extern "C" fn ffi_allow_entries(h: u64, out: *mut c_char, cap: usize) -> i32 {
    boundary(|| match with_node(h, |n| n.allow_entries()) {
        Ok(v) => json_out(v, out, cap),
        Err(c) => c,
    })
}

/// allow 首用记录读面（PF v2.0.1 TTL 显示面查询数据源；低频查询）：
/// 行 = {peer, entry_peer, proto, target, first_used}（首用墙钟 Unix 秒）
#[no_mangle]
pub extern "C" fn ffi_allow_usage_starts(h: u64, out: *mut c_char, cap: usize) -> i32 {
    boundary(|| match with_node(h, |n| n.allow_usage_starts()) {
        Ok(v) => {
            let rows: Vec<serde_json::Value> = v
                .into_iter()
                .map(|(peer, entry_peer, proto, target, t0)| {
                    serde_json::json!({
                        "peer": peer,
                        "entry_peer": entry_peer,
                        "proto": proto,
                        "target": target,
                        "first_used": t0,
                    })
                })
                .collect();
            json_out(rows, out, cap)
        }
        Err(c) => c,
    })
}

/// allow 登记（peer×proto×target + 双 TTL 秒；0 = 不过期）
#[no_mangle]
pub extern "C" fn ffi_allow_add(h: u64, in_json: *const c_char) -> i32 {
    boundary(|| {
        let a = match read_json::<InAllowAdd>(in_json) { Ok(v) => v, Err(c) => return c };
        match with_node(h, |n| {
            n.allow_add(&a.peer, &a.proto, &a.target, a.usage_ttl_secs, a.share_ttl_secs)
        }) {
            Ok(Ok(())) => FFI_OK,
            Ok(Err(e)) => fabric_err(e),
            Err(c) => c,
        }
    })
}

/// allow 回收（精确匹配移除；peer="*" 同组跨端下线）→ 移除条数
#[no_mangle]
pub extern "C" fn ffi_allow_revoke(h: u64, in_json: *const c_char, out: *mut c_char, cap: usize) -> i32 {
    boundary(|| {
        let a = match read_json::<InAllow>(in_json) { Ok(v) => v, Err(c) => return c };
        match with_node(h, |n| n.allow_revoke(&a.peer, &a.proto, &a.target)) {
            Ok(v) => json_out(v, out, cap),
            Err(c) => c,
        }
    })
}

/// allow renew（使用有效期续期：重置墙钟起点）→ 续期条数
#[no_mangle]
pub extern "C" fn ffi_allow_renew(h: u64, in_json: *const c_char, out: *mut c_char, cap: usize) -> i32 {
    boundary(|| {
        let a = match read_json::<InAllow>(in_json) { Ok(v) => v, Err(c) => return c };
        match with_node(h, |n| n.allow_renew(&a.peer, &a.proto, &a.target)) {
            Ok(v) => json_out(v, out, cap),
            Err(c) => c,
        }
    })
}

/// usage 双视图 → [源端聚合行[], 消费端聚合行[]]
#[no_mangle]
pub extern "C" fn ffi_usage_views(h: u64, out: *mut c_char, cap: usize) -> i32 {
    boundary(|| match with_node(h, |n| n.usage_views()) {
        Ok(v) => json_out(v, out, cap),
        Err(c) => c,
    })
}

/// 单对端双向用量汇总（FR-STAT-04 四元组×2）
#[no_mangle]
pub extern "C" fn ffi_usage_peer_summary(h: u64, in_json: *const c_char, out: *mut c_char, cap: usize) -> i32 {
    boundary(|| {
        let a = match read_json::<InPeer>(in_json) { Ok(v) => v, Err(c) => return c };
        match with_node(h, |n| n.usage_peer_summary(&a.peer)) {
            Ok(v) => json_out(v, out, cap),
            Err(c) => c,
        }
    })
}

/// 组权限池权威视图（G 侧）→ {"revision": u64, "members": [...], "entries": [...]}
#[no_mangle]
pub extern "C" fn ffi_group_view(h: u64, out: *mut c_char, cap: usize) -> i32 {
    boundary(|| match with_node(h, |n| n.group_view()) {
        Ok((revision, members, entries)) => json_out(json!({"revision": revision, "members": members, "entries": entries}), out, cap),
        Err(c) => c,
    })
}

/// 成员端本地快照缓存视图（未拉取时 revision=0 且 g_addr=null）
#[no_mangle]
pub extern "C" fn ffi_group_local_view(h: u64, out: *mut c_char, cap: usize) -> i32 {
    boundary(|| match with_node(h, |n| n.group_local_view()) {
        Ok(v) => json_out(v, out, cap),
        Err(c) => c,
    })
}

/// 组视图使用聚合（G 侧汇聚，4.7.5）
#[no_mangle]
pub extern "C" fn ffi_group_usage_view(h: u64, out: *mut c_char, cap: usize) -> i32 {
    boundary(|| match with_node(h, |n| n.group_usage_view()) {
        Ok(v) => json_out(v, out, cap),
        Err(c) => c,
    })
}

/// 管理员登记条目入组池（同 owner×proto×target 幂等覆盖）→ 新 revision
#[no_mangle]
pub extern "C" fn ffi_group_grant(h: u64, in_json: *const c_char, out: *mut c_char, cap: usize) -> i32 {
    boundary(|| {
        let a = match read_json::<InGroupGrant>(in_json) { Ok(v) => v, Err(c) => return c };
        match with_node(h, |n| n.group_grant(&a.proto, &a.target, a.usage_ttl_secs, a.share_ttl_secs)) {
            Ok(r) => json_out_res(r.map_err(|e| e.code().to_string()), out, cap),
            Err(c) => c,
        }
    })
}

/// 管理员撤销自己的池条目（条目不存在 = null）→ 新 revision 或 null
#[no_mangle]
pub extern "C" fn ffi_group_revoke(h: u64, in_json: *const c_char, out: *mut c_char, cap: usize) -> i32 {
    boundary(|| {
        let a = match read_json::<InGroupRevoke>(in_json) { Ok(v) => v, Err(c) => return c };
        match with_node(h, |n| n.group_revoke(&a.proto, &a.target)) {
            Ok(r) => json_out_res(r.map_err(|e| e.code().to_string()), out, cap),
            Err(c) => c,
        }
    })
}

/// 管理员轮换组口令（撤销全部组口令 → 重签共享口令 → 断开成员重入）→ 新口令明文
#[no_mangle]
pub extern "C" fn ffi_group_rotate(h: u64, out: *mut c_char, cap: usize) -> i32 {
    boundary(|| match with_node(h, |n| n.group_rotate()) {
        Ok(r) => json_out_res(r, out, cap),
        Err(c) => c,
    })
}

/// 管理员移除成员（条目整批回收 + revision+1 广播 + 断连）→ 新 revision 或 null
#[no_mangle]
pub extern "C" fn ffi_group_remove_member(h: u64, in_json: *const c_char, out: *mut c_char, cap: usize) -> i32 {
    boundary(|| {
        let a = match read_json::<InShortId>(in_json) { Ok(v) => v, Err(c) => return c };
        match with_node(h, |n| n.group_remove_member(&a.short_id)) {
            Ok(r) => json_out_res(r.map_err(|e| e.code().to_string()), out, cap),
            Err(c) => c,
        }
    })
}

// ---------- 简单查询（int 直返 / JSON 出） ----------

/// 对端是否已通过口令验证：1 = 是，0 = 否；负数 = 错误
#[no_mangle]
pub extern "C" fn ffi_is_verified(h: u64, peer: *const c_char) -> i32 {
    boundary(|| {
        let p = match read_str(peer) { Ok(s) => s, Err(c) => return c };
        match with_node(h, |n| n.is_verified(p)) {
            Ok(v) => if v { 1 } else { 0 },
            Err(c) => c,
        }
    })
}

/// 对端连接状态码：0 = 无记录，1=Discovering 2=Dialing 3=Handshaking 4=Connected 5=Offline 6=Closed；负数 = 错误
#[no_mangle]
pub extern "C" fn ffi_peer_state(h: u64, peer: *const c_char) -> i32 {
    boundary(|| {
        let p = match read_str(peer) { Ok(s) => s, Err(c) => return c };
        match with_node(h, |n| n.peer_state(p)) {
            Ok(Some(s)) => match s {
                ConnState::Discovering => 1,
                ConnState::Dialing => 2,
                ConnState::Handshaking => 3,
                ConnState::Connected => 4,
                ConnState::Offline => 5,
                ConnState::Closed => 6,
            },
            Ok(None) => 0,
            Err(c) => c,
        }
    })
}

/// 对端协议能力集（AUTH 握手双向交换登记）→ [协议名]
#[no_mangle]
pub extern "C" fn ffi_peer_caps(h: u64, peer: *const c_char, out: *mut c_char, cap: usize) -> i32 {
    boundary(|| {
        let p = match read_str(peer) { Ok(s) => s, Err(c) => return c };
        match with_node(h, |n| n.peer_caps_of(p)) {
            Ok(v) => json_out(v, out, cap),
            Err(c) => c,
        }
    })
}

// ---------- 低频同步方法统一分发（保持 facade 权威） ----------

/// 低频查询统一入口：method ∈ {group_created, group_token_issue, peer_alias_of}；
/// args_json = 无参方法传 NULL 或 "{}"。method 未登记 = FFI_ERR_BAD_METHOD。
#[no_mangle]
pub extern "C" fn ffi_call_json(
    h: u64,
    method: *const c_char,
    args_json: *const c_char,
    out: *mut c_char,
    cap: usize,
) -> i32 {
    boundary(|| {
        let m = match read_str(method) { Ok(s) => s, Err(c) => return c };
        let r: Result<serde_json::Value, i32> = match m {
            "group_created" => with_node_r(h, |n| Ok(json!(n.group_created()))),
            "group_token_issue" => with_node_r(h, |n| match n.group_token_issue() {
                Ok((record, plaintext)) => Ok(json!({"record": record, "plaintext": plaintext})),
                Err(e) => Err(fabric_err(e)),
            }),
            "peer_alias_of" => {
                let a = match read_json::<InPeer>(args_json) { Ok(v) => v, Err(c) => return c };
                with_node_r(h, |n| Ok(json!(n.peer_alias_of(&a.peer))))
            }
            other => return fabric_err(format!("未知方法: {other}")),
        };
        match r {
            Ok(v) => json_out(v, out, cap),
            Err(c) => c,
        }
    })
}

// ---------- 异步动作显式函数（统一 block_on + timeout_ms；0 = 缺省 30s） ----------

/// 拨号（addr 须含 /p2p/<PeerId> 段；连接建立事实由事件泵 / wait_connected 承载）
#[no_mangle]
pub extern "C" fn ffi_dial(h: u64, addr: *const c_char, timeout_ms: u64) -> i32 {
    boundary(|| {
        let a = match read_str(addr) { Ok(s) => s.to_string(), Err(c) => return c };
        let Some(node) = HANDLES.node(h) else { return FFI_ERR_BAD_HANDLE };
        let t = timeout_or_default(timeout_ms);
        // timeout 构造需在 runtime 上下文内（Sleep::new_timeout 构造即取 Handle::current）
        match runtime().block_on(async { tokio::time::timeout(t, node.dial(&a)).await }) {
            Ok(Ok(())) => FFI_OK,
            Ok(Err(e)) => fabric_err(e),
            Err(_) => fabric_err(format!("dial 超时（{timeout_ms}ms）")),
        }
    })
}

/// DHT 按需查询（2026-12-08 降级链发现源）：投递 kad.get_record（key=/fabric/dev/<peer>），
/// 无同步返回值——命中地址经 GetRecord 事件回流 known_peers，上层轮询 ffi_known_peers 感知。
#[no_mangle]
pub extern "C" fn ffi_dht_lookup(h: u64, peer: *const c_char) -> i32 {
    boundary(|| {
        let p = match read_str(peer) { Ok(s) => s.to_string(), Err(c) => return c };
        let Some(node) = HANDLES.node(h) else { return FFI_ERR_BAD_HANDLE };
        match runtime().block_on(node.dht_lookup(&p)) {
            Ok(()) => FFI_OK,
            Err(e) => fabric_err(e),
        }
    })
}

/// 等待对端到达 Connected（PF 4.3 状态机）
#[no_mangle]
pub extern "C" fn ffi_wait_connected(h: u64, peer: *const c_char, timeout_ms: u64) -> i32 {
    boundary(|| {
        let p = match read_str(peer) { Ok(s) => s.to_string(), Err(c) => return c };
        let Some(node) = HANDLES.node(h) else { return FFI_ERR_BAD_HANDLE };
        match runtime().block_on(node.wait_connected(&p, timeout_or_default(timeout_ms))) {
            Ok(()) => FFI_OK,
            Err(e) => fabric_err(e),
        }
    })
}

/// 等待对端口令验证通过（出站业务子流前置条件，PF v1.3 4.6.2）
#[no_mangle]
pub extern "C" fn ffi_wait_verified(h: u64, peer: *const c_char, timeout_ms: u64) -> i32 {
    boundary(|| {
        let p = match read_str(peer) { Ok(s) => s.to_string(), Err(c) => return c };
        let Some(node) = HANDLES.node(h) else { return FFI_ERR_BAD_HANDLE };
        match runtime().block_on(node.wait_verified(&p, timeout_or_default(timeout_ms))) {
            Ok(()) => FFI_OK,
            Err(e) => fabric_err(e),
        }
    })
}

// ---------- 组协议 client（G 节点协调面，PF v1.4 4.7） ----------

/// 成员端拉取组快照（入组/重连补拉）→ LocalSnapshot JSON
#[no_mangle]
pub extern "C" fn ffi_group_snapshot(h: u64, addr: *const c_char, timeout_ms: u64, out: *mut c_char, cap: usize) -> i32 {
    boundary(|| {
        let a = match read_str(addr) { Ok(s) => s.to_string(), Err(c) => return c };
        let Some(node) = HANDLES.node(h) else { return FFI_ERR_BAD_HANDLE };
        let t = timeout_or_default(timeout_ms);
        match runtime().block_on(async { tokio::time::timeout(t, group_snapshot(&node, &a)).await }) {
            Ok(Ok(snap)) => json_out(snap, out, cap),
            Ok(Err(e)) => fabric_err(e),
            Err(_) => { set_last_error(FFI_ERR_TIMEOUT_MSG); FFI_ERR_TIMEOUT }
        }
    })
}

/// 成员端登记条目入组池（幂等覆盖）→ 新 revision
#[no_mangle]
pub extern "C" fn ffi_group_register(
    h: u64,
    addr: *const c_char,
    proto: *const c_char,
    target: *const c_char,
    usage_ttl_secs: u64,
    share_ttl_secs: u64,
    timeout_ms: u64,
    out: *mut u64,
) -> i32 {
    boundary(|| {
        let (a, p, tg) = match (read_str(addr), read_str(proto), read_str(target)) {
            (Ok(a), Ok(p), Ok(tg)) => (a.to_string(), p.to_string(), tg.to_string()),
            _ => return FFI_ERR_BAD_ARGS,
        };
        let Some(node) = HANDLES.node(h) else { return FFI_ERR_BAD_HANDLE };
        let f = group_register(&node, &a, &p, &tg, usage_ttl_secs, share_ttl_secs);
        match runtime().block_on(async { tokio::time::timeout(timeout_or_default(timeout_ms), f).await }) {
            Ok(Ok(rev)) => u64_out(Ok(rev), out),
            Ok(Err(e)) => fabric_err(e),
            Err(_) => { set_last_error(FFI_ERR_TIMEOUT_MSG); FFI_ERR_TIMEOUT }
        }
    })
}

/// 成员端撤销自己的池条目 → 新 revision
#[no_mangle]
pub extern "C" fn ffi_group_revoke_remote(
    h: u64,
    addr: *const c_char,
    proto: *const c_char,
    target: *const c_char,
    timeout_ms: u64,
    out: *mut u64,
) -> i32 {
    boundary(|| {
        let (a, p, tg) = match (read_str(addr), read_str(proto), read_str(target)) {
            (Ok(a), Ok(p), Ok(tg)) => (a.to_string(), p.to_string(), tg.to_string()),
            _ => return FFI_ERR_BAD_ARGS,
        };
        let Some(node) = HANDLES.node(h) else { return FFI_ERR_BAD_HANDLE };
        let f = group_revoke(&node, &a, &p, &tg);
        match runtime().block_on(async { tokio::time::timeout(timeout_or_default(timeout_ms), f).await }) {
            Ok(Ok(rev)) => u64_out(Ok(rev), out),
            Ok(Err(e)) => fabric_err(e),
            Err(_) => { set_last_error(FFI_ERR_TIMEOUT_MSG); FFI_ERR_TIMEOUT }
        }
    })
}

/// 成员端退组 → 新 revision
#[no_mangle]
pub extern "C" fn ffi_group_leave(h: u64, addr: *const c_char, timeout_ms: u64, out: *mut u64) -> i32 {
    boundary(|| {
        let a = match read_str(addr) { Ok(s) => s.to_string(), Err(c) => return c };
        let Some(node) = HANDLES.node(h) else { return FFI_ERR_BAD_HANDLE };
        let f = group_leave(&node, &a);
        match runtime().block_on(async { tokio::time::timeout(timeout_or_default(timeout_ms), f).await }) {
            Ok(Ok(rev)) => u64_out(Ok(rev), out),
            Ok(Err(e)) => fabric_err(e),
            Err(_) => { set_last_error(FFI_ERR_TIMEOUT_MSG); FFI_ERR_TIMEOUT }
        }
    })
}

/// 超时文案（与 FFI_ERR_TIMEOUT 配套）
const FFI_ERR_TIMEOUT_MSG: &str = "基座异步动作超时";

#[cfg(test)]
mod tests {
    use super::*;

    /// 回归（FFI-LEAK-01）：out=NULL 必须先拒——节点与事件泵不得先入句柄表。
    /// 修复前：先 insert 再查 out → 调用方拿不到句柄，节点+泵整组泄漏。
    #[test]
    fn node_new_null_out_rejects_without_leak() {
        let _g = crate::handle::TEST_GUARD.lock().expect("poisoned");
        // 端口 0 = 双传输关闭（无监听副作用）；key 落 /tmp 随进程唯一
        let key = std::env::temp_dir().join(format!("fabric-ffi-leak-{}.key", std::process::id()));
        let cfg = serde_json::json!({"quic_port": 0, "tcp_port": 0, "key_file": key.to_string_lossy()});
        let cfg_json = CString::new(cfg.to_string()).unwrap();
        let before = HANDLES.len();
        let rc = ffi_node_new(cfg_json.as_ptr(), 0, NodeCbs { event_fn: None }, std::ptr::null_mut(), std::ptr::null_mut());
        let _ = std::fs::remove_file(&key);
        assert_eq!(rc, FFI_ERR_BAD_ARGS, "out=NULL 返回码必须是 BAD_ARGS");
        assert_eq!(HANDLES.len(), before, "out=NULL 不得留下句柄条目（节点+泵泄漏）");
    }
}
