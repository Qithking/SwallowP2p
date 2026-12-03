//! fabric.h 契约文本 + 构建期同步断言（FR-BIND-08：手写头，不引 cbindgen）
//!
//! 同步断言测试：从本 crate 源码提取全部 `extern "C" fn` 导出符号，
//! 逐一断言在 FABRIC_H 中有声明——新增 FFI 函数漏改头文件 = 测试红。

/// C ABI 头文件契约（发布资产随二进制附带 fabric.h）
pub const FABRIC_H: &str = r#"/*
 * fabric.h —— PeerFabric C ABI 契约（FR-BIND-08 / PFA FD-15）
 * ABI_VERSION: 1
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

#ifdef __cplusplus
}
#endif

#endif /* FABRIC_H */
"#;

/// 从源码提取 `extern "C" fn <name>` 导出符号（include_str 编译期嵌入，测试随源码漂移）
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

    /// 同步断言：lib/error/node 全部导出符号在 fabric.h 中有声明（FR-BIND-08 构建期契约）
    #[test]
    fn header_covers_all_exports() {
        const SRCS: [&str; 2] = [include_str!("error.rs"), include_str!("node.rs")];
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
        assert!(FABRIC_H.contains("ABI_VERSION: 1"));
        assert_eq!(crate::ABI_VERSION, 1);
    }
}
