//! fabric.h 契约文本 + 构建期同步断言（FR-BIND-08：手写头，不引 cbindgen）
//!
//! 同步断言测试：从本 crate 源码提取全部 `extern "C" fn` 导出符号，
//! 逐一断言在 FABRIC_H 中有声明——新增 FFI 函数漏改头文件 = 测试红。

/// C ABI 头文件契约（发布资产随二进制附带 fabric.h）
pub const FABRIC_H: &str = r#"/*
 * fabric.h —— PeerFabric C ABI 契约（FR-BIND-08 / PFA FD-15）
 * ABI_VERSION: 2
 *
 * 约定：
 *  - 返回码：0 = 成功；负数 = FFI 层通用错误；正数 = 基座 FabricError（详情经 ffi_last_error）
 *  - 字符串均为 UTF-8、NUL 结尾；带 out/cap 参数的函数：out=NULL 返回所需字节数（正数），
 *    cap 不足返回 FFI_ERR_BUF_TOO_SMALL
 *  - 回调在基座 runtime 线程执行，须快速返回；指针参数仅回调期内有效，须在回调内拷贝
 *  - ffi_node_shutdown 返回后，该节点注册的回调不再触发
 *  - 句柄：u64 单调递增不复用；悬垂句柄返回 FFI_ERR_BAD_HANDLE；
 *    ffi_node_shutdown / ffi_registry_free 成对释放
 *  - 禁止在宿主 async 运行时上下文内调用（内部 block_on 会 panic）
 */
#ifndef FABRIC_H
#define FABRIC_H

#include <stdint.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

/* ---- 返回码 ---- */
#define FFI_OK                    0
#define FFI_ERR_BAD_HANDLE      (-1) /* 句柄不存在/已释放 */
#define FFI_ERR_BAD_ARGS        (-2) /* 入参指针为空或非法 */
#define FFI_ERR_BUF_TOO_SMALL   (-3) /* 输出缓冲不足 */
#define FFI_ERR_TIMEOUT         (-4) /* 异步动作超时 */
#define FFI_ERR_RUNTIME_GONE    (-5) /* 基座运行时通道关闭 */
#define FFI_ERR_BAD_METHOD      (-6) /* ffi_call_json 未知方法名 */
#define FFI_ERR_BAD_JSON        (-7) /* JSON 入参解析失败 */
#define FFI_ERR_PANIC           (-8) /* panic 已拦截 */
#define FFI_ERR_NO_FRAME        (-9) /* 解码器缓冲不足一帧（非致命，继续 feed） */
#define FFI_ERR_FABRIC          (1)  /* 基座 FabricError（文本经 ffi_last_error） */

/* ---- 节点回调集 ---- */
typedef struct ffi_node_callbacks {
    /* 事件泵：node_event 为 NodeEvent JSON（指针仅回调期内有效） */
    void (*event_fn)(void *ud, const char *node_event_json);
} ffi_node_callbacks;

/* ---- 版本 / 错误 ---- */
const char *ffi_last_error(void);
int32_t ffi_version(char *buf, size_t cap);

/* ---- 注册表 ---- */
int32_t ffi_registry_new(int32_t builtin, uint64_t *out);
/* 创建注册表（内建转换器不含 StreamCast；供绑定层自行注册 cast converter） */
int32_t ffi_registry_new_no_cast(uint64_t *out);
int32_t ffi_registry_free(uint64_t registry);

/* ---- 节点生命周期 ---- */
int32_t ffi_node_new(const char *cfg_json, uint64_t registry,
                     ffi_node_callbacks cbs, void *ud, uint64_t *out_node);
int32_t ffi_node_shutdown(uint64_t node);

/* ---- 低频查询统一分发 ----
 * method ∈ {group_created, group_token_issue, peer_alias_of}；args_json 无参传 NULL */
int32_t ffi_call_json(uint64_t node, const char *method, const char *args_json,
                      char *out, size_t cap);

/* ---- 查询（JSON 进出；out=NULL 查询所需大小） ---- */
int32_t ffi_status(uint64_t node, char *out, size_t cap);
int32_t ffi_known_peers(uint64_t node, char *out, size_t cap);
int32_t ffi_peers_snapshot(uint64_t node, char *out, size_t cap);
int32_t ffi_token_list(uint64_t node, char *out, size_t cap);
int32_t ffi_token_create(uint64_t node, const char *in_json, char *out, size_t cap);
int32_t ffi_token_fixed_set(uint64_t node, const char *in_json, char *out, size_t cap);
int32_t ffi_token_revoke(uint64_t node, const char *in_json, char *out, size_t cap);
int32_t ffi_sweep_expired(uint64_t node, char *out, size_t cap);
int32_t ffi_add_credential(uint64_t node, const char *in_json);
int32_t ffi_allow_entries(uint64_t node, char *out, size_t cap);
int32_t ffi_allow_usage_starts(uint64_t node, char *out, size_t cap);
int32_t ffi_allow_add(uint64_t node, const char *in_json);
int32_t ffi_allow_revoke(uint64_t node, const char *in_json, char *out, size_t cap);
int32_t ffi_allow_renew(uint64_t node, const char *in_json, char *out, size_t cap);
int32_t ffi_usage_views(uint64_t node, char *out, size_t cap);
int32_t ffi_usage_peer_summary(uint64_t node, const char *in_json, char *out, size_t cap);
int32_t ffi_group_view(uint64_t node, char *out, size_t cap);
int32_t ffi_group_local_view(uint64_t node, char *out, size_t cap);
int32_t ffi_group_usage_view(uint64_t node, char *out, size_t cap);
int32_t ffi_group_grant(uint64_t node, const char *in_json, char *out, size_t cap);
int32_t ffi_group_revoke(uint64_t node, const char *in_json, char *out, size_t cap);
int32_t ffi_group_rotate(uint64_t node, char *out, size_t cap);
int32_t ffi_group_remove_member(uint64_t node, const char *in_json, char *out, size_t cap);
int32_t ffi_is_verified(uint64_t node, const char *peer); /* 返回 1/0 */
/* 状态码：0=无记录 1=Discovering 2=Dialing 3=Handshaking 4=Connected 5=Offline 6=Closed */
int32_t ffi_peer_state(uint64_t node, const char *peer);
int32_t ffi_peer_caps(uint64_t node, const char *peer, char *out, size_t cap);

/* ---- 异步动作（timeout_ms，0 = 缺省 30s） ---- */
int32_t ffi_dial(uint64_t node, const char *addr, uint64_t timeout_ms);
int32_t ffi_dht_lookup(uint64_t node, const char *peer);
int32_t ffi_wait_connected(uint64_t node, const char *peer, uint64_t timeout_ms);
int32_t ffi_wait_verified(uint64_t node, const char *peer, uint64_t timeout_ms);

/* ---- 组协议 client（G 节点协调面） ---- */
int32_t ffi_group_snapshot(uint64_t node, const char *addr, uint64_t timeout_ms,
                           char *out, size_t cap);
int32_t ffi_group_register(uint64_t node, const char *addr, const char *proto,
                           const char *target, uint64_t usage_ttl_secs,
                           uint64_t share_ttl_secs, uint64_t timeout_ms, uint64_t *out);
int32_t ffi_group_revoke_remote(uint64_t node, const char *addr, const char *proto,
                                const char *target, uint64_t timeout_ms, uint64_t *out);
int32_t ffi_group_leave(uint64_t node, const char *addr, uint64_t timeout_ms, uint64_t *out);

/* ---- 数据面：会话（FR-BIND-08 批次 1） ---- */
typedef struct ffi_session_callbacks {
    /* 数据帧：kind ∈ {0x01 Data, 0x02 Close, 0x03 Ack, 0x04 Ping, 0x05 Meta}；
     * data 仅回调期内有效，须拷贝 */
    void (*data_fn)(void *ud, uint64_t session, uint8_t kind, uint8_t flags,
                    const uint8_t *data, uint32_t len);
    /* 会话关闭：err 空串 = 正常（EOF/主动关闭），非空 = 协议违规文本 */
    void (*close_fn)(void *ud, uint64_t session, const char *err);
} ffi_session_callbacks;

/* 打开出站隧道：reader 交读泵（data_fn 逐帧回调），writer 留写桥。
 * timeout_ms：0 = 缺省 30s（连接建立超时） */
int32_t ffi_open_tunnel(uint64_t node, const char *addr, const char *proto,
                        const char *target, uint64_t timeout_ms,
                        ffi_session_callbacks cbs, void *ud, uint64_t *out_session);
int32_t ffi_session_write(uint64_t session, uint8_t kind, uint8_t flags,
                          const uint8_t *data, uint32_t len);
int32_t ffi_session_close(uint64_t session, const char *reason);
/* 返回 1 = 已达上限应断连；0 = 未达上限或无治理面 */
int32_t ffi_session_report_violation(uint64_t session, const char *kind);

/* ---- 数据面：帧编解码（PF 附录B 权威格式：len u32 LE + kind + flags + payload） ---- */
int32_t ffi_decoder_new(uint64_t *out_decoder);
int32_t ffi_decoder_feed(uint64_t decoder, const uint8_t *data, uint32_t len);
/* 弹出一帧：缓冲不足一帧 = FFI_ERR_NO_FRAME；out=NULL → 所需字节数；cap 不足 = FFI_ERR_BUF_TOO_SMALL（out_len 写所需，协商不消费帧，扩容重试取回同一帧） */
int32_t ffi_decoder_next(uint64_t decoder, uint8_t *out_kind, uint8_t *out_flags,
                         uint8_t *out, size_t cap, uint32_t *out_len);
/* 编码一帧（写侧纯函数）；out=NULL / cap 不足 → 返回所需字节数 */
int32_t ffi_frame_encode(uint8_t kind, uint8_t flags, const uint8_t *payload,
                         uint32_t len, uint8_t *out, size_t cap, uint32_t *out_len);

/* ---- 数据面：转换器注册（提供端协议会话入口） ---- */
typedef struct ffi_converter_callbacks {
    /* 会话打开：ctx_json = {session_id, peer, proto, params, limits}（Duration=秒） */
    void (*open_fn)(void *ud, uint64_t session, const char *ctx_json);
    /* data_fn 已注册 = 泵模式（逐帧回调）；未注册 = 流模式（io 由 blockstream 消费） */
    void (*data_fn)(void *ud, uint64_t session, uint8_t kind, uint8_t flags,
                    const uint8_t *data, uint32_t len);
    /* 会话关闭：err 空串 = 正常（EOF/主动关闭/abort），非空 = 协议违规文本 */
    void (*close_fn)(void *ud, uint64_t session, const char *err);
} ffi_converter_callbacks;

int32_t ffi_registry_register_converter(uint64_t registry, const char *proto,
                                        ffi_converter_callbacks cbs, void *ud);

/* ---- 数据面：块流传输（PF 6.7；progress bytes = 累计字节：send=已发 / recv=已收） ---- */
typedef void (*ffi_progress_fn)(void *ud, uint64_t bytes);

int32_t ffi_resume_store_new(uint64_t *out_store);
/* 发起发送：begin_json = {"job_id","path","total_len"}（op 由基座填 fs-begin）；
 * 随后 send_chunk 从头喂满 total_len 字节 → send_end → job_wait 收尾 */
int32_t ffi_blockstream_send(uint64_t node, const char *addr, const char *proto,
                             const char *target, uint64_t timeout_ms,
                             const char *begin_json, ffi_progress_fn progress_fn,
                             void *ud, uint64_t *out_job);
int32_t ffi_blockstream_send_chunk(uint64_t job, const uint8_t *data, uint32_t len);
int32_t ffi_blockstream_send_end(uint64_t job);
/* 消费端主动拉取：resume_store = 断点续传存储句柄（0 = 临时 InMemory）；
 * 块数据经 recv_read 弹出，BEGIN 经 job_info（完成后）查询 */
int32_t ffi_blockstream_recv(uint64_t node, const char *addr, const char *proto,
                             const char *target, uint64_t timeout_ms, uint64_t resume_store,
                             ffi_progress_fn progress_fn, void *ud, uint64_t *out_job);
/* 提供端承接推送（converter 流模式会话上跑 recv_file；会话句柄随即失效） */
int32_t ffi_blockstream_recv_file(uint64_t session, uint64_t resume_store,
                                  ffi_progress_fn progress_fn, void *ud, uint64_t *out_job);
/* 弹出块数据（阻塞；返回 0 长度 = EOF，即传输完成） */
int32_t ffi_blockstream_recv_read(uint64_t job, uint8_t *out, uint32_t cap, uint32_t *out_len);
int32_t ffi_blockstream_job_info(uint64_t job, char *out, size_t cap);
int32_t ffi_blockstream_job_wait(uint64_t job, uint64_t timeout_ms);
int32_t ffi_blockstream_job_abort(uint64_t job);

/* ---- 数据面：cast 本地共享面（PF 6.12） ---- */
int32_t ffi_cast_hub_new(uint64_t *out_hub);
/* 注册 StreamCast converter（绑 hub）到注册表；内建注册表已含 cast 协议 → 重名 = 正数段 */
int32_t ffi_registry_register_cast(uint64_t registry, uint64_t hub);
/* 注册 PrintGw converter（注入 CUPS 后端，macOS/Linux）到注册表 */
int32_t ffi_registry_register_print(uint64_t registry);

typedef struct ffi_cast_provider_callbacks {
    /* 观众反馈（FR-CAST-03：rtt / 丢包 ppm / 抖动 / 缓冲水位） */
    void (*feedback_fn)(void *ud, uint32_t rtt_ms, uint32_t loss_ppm,
                        uint32_t jitter_ms, uint32_t buf_ms);
    /* 观众接入 / 离开（joined = 1/0；peer 仅回调期内有效，须拷贝） */
    void (*viewer_fn)(void *ud, int32_t joined, const char *peer);
} ffi_cast_provider_callbacks;

int32_t ffi_cast_provide(uint64_t hub, const char *channel,
                         ffi_cast_provider_callbacks cbs, void *ud, uint64_t *out_sink);
/* 推送一帧进扇出通道（payload = 12B 帧头 + 裸帧数据） */
int32_t ffi_cast_sink_push(uint64_t sink, const uint8_t *data, uint32_t len);
/* 取消 provider 注册；返回 1 = 本机持有并已拆，0 = 不持有 */
int32_t ffi_cast_take_provider(uint64_t hub, const char *channel);

typedef struct ffi_cast_watch_callbacks {
    /* 视频帧（12B 帧头已解析投影；data 仅回调期内有效，须拷贝） */
    void (*frame_fn)(void *ud, uint32_t stream, uint32_t seq, uint32_t ts_ms,
                     const uint8_t *data, uint32_t len);
    /* 档位边界通知（FR-CAST-04） */
    void (*tier_fn)(void *ud, uint32_t tier);
    /* 子流断开（撤销 / 空闲 / 超时 / 对端 CLOSE） */
    void (*closed_fn)(void *ud);
} ffi_cast_watch_callbacks;

int32_t ffi_cast_watch(uint64_t hub, const char *channel,
                       ffi_cast_watch_callbacks cbs, void *ud, uint64_t *out_slot);
/* 更新观众反馈槽（基座按周期取值发反馈帧） */
int32_t ffi_cast_feedback_update(uint64_t slot, uint32_t rtt_ms, uint32_t loss_ppm,
                                 uint32_t jitter_ms, uint32_t buf_ms);
/* 解析 12B 视频帧头（stream/seq/ts_ms 各 u32 LE）；缓冲不足 12B = FFI_ERR_BAD_ARGS */
int32_t ffi_cast_parse_header(const uint8_t *data, uint32_t len,
                              uint32_t *out_stream, uint32_t *out_seq, uint32_t *out_ts);

/* ---- 轻句柄统一释放（decoder / resume_store / block job / cast hub / sink / slot；
 *      node / registry / session 有专用释放，误用 = FFI_ERR_BAD_HANDLE） ---- */
int32_t ffi_handle_free(uint64_t handle);

#ifdef __cplusplus
}
#endif

#endif /* FABRIC_H */
"#;

/// 从源码提取 `extern "C" fn <name>` 导出符号（include_str 编译期嵌入，测试随源码漂移）
#[cfg(test)]
fn exported_syms(src: &str) -> Vec<&str> {
    const PAT: &str = "extern \"C\" fn ";
    let mut syms = Vec::new();
    let mut rest = src;
    while let Some(i) = rest.find(PAT) {
        let after = &rest[i + PAT.len()..];
        let end = after
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(after.len());
        let name = &after[..end];
        if !name.is_empty() {
            syms.push(name);
        }
        rest = after;
    }
    syms
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 同步断言：全部源文件导出符号在 fabric.h 中有声明（FR-BIND-08 构建期契约）
    #[test]
    fn header_covers_all_exports() {
        const SRCS: [&str; 8] = [
            include_str!("error.rs"),
            include_str!("node.rs"),
            include_str!("session.rs"),
            include_str!("codec.rs"),
            include_str!("converter.rs"),
            include_str!("blockstream.rs"),
            include_str!("cast.rs"),
            include_str!("handle.rs"),
        ];
        let mut total = 0;
        for (i, src) in SRCS.iter().enumerate() {
            for sym in exported_syms(src) {
                total += 1;
                let decl = format!("{sym}(");
                assert!(
                    FABRIC_H.contains(&decl),
                    "文件#{i} 导出 {sym} 未在 fabric.h 声明（同步断言失败）"
                );
            }
        }
        assert!(total >= 30, "导出符号异常稀少（{total}），提取逻辑疑似失效");
    }

    /// fabric.h 必须携带 ABI 版本标记（ffi_version 双报口径）
    #[test]
    fn header_pins_abi_version() {
        assert!(FABRIC_H.contains("ABI_VERSION: 2"));
        assert_eq!(crate::ABI_VERSION, 2);
    }
}
