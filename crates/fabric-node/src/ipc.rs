//! 本地 IPC 查询通道（PF v1.3 4.6.6：M2 IPC 上线，runtime.json 文件通道退役为诊断快照）
//!
//! 形态：UDS `~/.fabric/ipc.sock`（非 unix 平台无此通道）；JSON 行协议——请求一行
//! `{"op":...}`，应答一行 JSON。查询 op=query（运行态快照）；组动作 op（PF v1.4 第 9 章，
//! serve [group] 形态）：group_view / group_grant / group_revoke / group_remove / group_rotate，
//! 仅分组角色端（G）生效；allow_renew（PF v1.4 7.4.1 使用有效期续期，独立/组形态通用）。
//! 仅本机受信面；单连接单查询，读行 5s 超时防悬挂。

use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

use crate::FabricNode;

/// IPC 套接字文件名（`~/.fabric/` 下；cli 客户端与 node 服务端共用，防路径漂移）
pub const IPC_SOCK_NAME: &str = "ipc.sock";

/// 读行超时（防客户端 connect 后不发数据悬挂占任务）
const IPC_READ_TIMEOUT: Duration = Duration::from_secs(5);

/// 启动本地 IPC 查询服务（FabricNode::new 装配；bind 失败仅记日志，不中断节点主流程）
pub(crate) fn spawn_ipc(node: Arc<FabricNode>) {
    let dir = crate::config::NodeConfig::default_fabric_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = node.config().ipc_sock.clone().unwrap_or_else(|| dir.join(IPC_SOCK_NAME));
    // daemon 重启后旧 sock 不可连（bind 会报地址占用），先清理
    let _ = std::fs::remove_file(&path);
    let listener = match tokio::net::UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            tracing::warn!(err = %e, path = %path.display(), "IPC 查询通道监听失败");
            return;
        }
    };
    tracing::info!(path = %path.display(), "IPC 查询通道就绪");
    tokio::spawn(async move {
        loop {
            match listener.accept().await {
                // 并发处理查询：防慢客户端阻塞 accept 循环
                Ok((stream, _)) => {
                    tokio::spawn(handle_query(node.clone(), stream));
                }
                Err(e) => {
                    tracing::warn!(err = %e, "IPC accept 失败");
                }
            }
        }
    });
}

/// 单连接：读一行请求 → 按 op 分派 → 写一行应答（单查询短连接）
async fn handle_query(node: Arc<FabricNode>, stream: tokio::net::UnixStream) {
    let mut reader = tokio::io::BufReader::new(stream);
    let mut line = String::new();
    let read = tokio::time::timeout(IPC_READ_TIMEOUT, reader.read_line(&mut line)).await;
    let reply = match read {
        Ok(Ok(n)) if n > 0 => match serde_json::from_str::<serde_json::Value>(&line) {
            Ok(v) => dispatch(&node, &v).await,
            Err(e) => serde_json::json!({ "error": format!("请求解析失败: {e}") }),
        },
        _ => return, // 读空 / 超时 / EOF：直接断开
    };
    if let Ok(mut out) = serde_json::to_string(&reply) {
        out.push('\n');
        let _ = reader.get_mut().write_all(out.as_bytes()).await;
    }
}

/// op 分派：查询 op=query（运行态快照，与 runtime.json 同口径）；组动作 op 见 PF v1.4 第 9 章
async fn dispatch(node: &Arc<FabricNode>, v: &serde_json::Value) -> serde_json::Value {
    use serde_json::json;
    let op = v.get("op").and_then(|o| o.as_str());
    match op {
        Some("query") => {
            let st = node.state();
            json!({
                "pid": std::process::id(),
                "peer_id": st.peer_id,
                "quic_port": st.quic_port,
                "tcp_port": st.tcp_port,
                "connections_active": st.connections_active,
                "connections_via_relay": st.connections_via_relay,
                "sessions_active": st.sessions_active,
                "total_bytes_tx": st.total_bytes_tx,
                "total_bytes_rx": st.total_bytes_rx,
                "peers": node.peers_snapshot(),
                // 权限维度使用统计（FR-STAT-04）：聚合明细，CLI 按源端/消费端视图呈现
                "usage": node.usage.aggs(),
            })
        }
        // 组视图使用统计（FR-STAT-04 三视图之组视图）：G 角色 = 池汇聚权威；成员角色暂不支持远程查询
        Some("group_usage") => {
            if node.group.enabled() {
                json!({
                    "ok": true,
                    "role": "g",
                    "usage": serde_json::to_value(node.group.usage_view()).unwrap_or_default(),
                })
            } else {
                json!({ "ok": false, "error": "组视图在 G 节点汇聚，请于分组角色节点查询" })
            }
        }
        // 组权限池视图：G = 池权威视图；成员 serve = 本地快照缓存
        Some("group_view") => {
            let (role, revision, members, entries) = if node.group.enabled() {
                let (rev, m, e) = node.group_view();
                ("g", rev, m, e)
            } else {
                let snap = node.group_local_view();
                ("member", snap.revision, snap.members, snap.entries)
            };
            json!({
                "ok": true,
                "role": role,
                "revision": revision,
                "members": serde_json::to_value(&members).unwrap_or_default(),
                "entries": serde_json::to_value(&entries).unwrap_or_default(),
            })
        }
        // 管理员登记条目入组池（同 owner×proto×target 幂等覆盖）
        Some("group_grant") => {
            let (Some(proto), Some(target)) = (
                v.get("proto").and_then(|x| x.as_str()),
                v.get("target").and_then(|x| x.as_str()),
            ) else {
                return json!({ "ok": false, "error": "缺少 proto/target" });
            };
            let usage = v.get("usage_ttl_secs").and_then(|x| x.as_u64()).unwrap_or(0);
            let share = v.get("share_ttl_secs").and_then(|x| x.as_u64()).unwrap_or(0);
            match node.group_grant(proto, target, usage, share) {
                Ok(rev) => json!({ "ok": true, "revision": rev }),
                Err(e) => json!({ "ok": false, "error": e.code() }),
            }
        }
        // 管理员撤销自己的池条目（条目不存在返回 ok=false）
        Some("group_revoke") => {
            let (Some(proto), Some(target)) = (
                v.get("proto").and_then(|x| x.as_str()),
                v.get("target").and_then(|x| x.as_str()),
            ) else {
                return json!({ "ok": false, "error": "缺少 proto/target" });
            };
            match node.group_revoke(proto, target) {
                Ok(Some(rev)) => json!({ "ok": true, "revision": rev }),
                Ok(None) => json!({ "ok": false, "error": "条目不存在" }),
                Err(e) => json!({ "ok": false, "error": e.code() }),
            }
        }
        // 管理员移除成员（条目整批回收 + 在建会话断开）
        Some("group_remove") => {
            let Some(short_id) = v.get("short_id").and_then(|x| x.as_str()) else {
                return json!({ "ok": false, "error": "缺少 short_id" });
            };
            match node.group_remove_member(short_id) {
                Ok(Some(rev)) => json!({ "ok": true, "revision": rev }),
                Ok(None) => json!({ "ok": false, "error": "成员不存在" }),
                Err(e) => json!({ "ok": false, "error": e.code() }),
            }
        }
        // 管理员轮换组口令（一次性输出新明文；断开全部成员，凭新口令重入）
        Some("group_rotate") => match node.group_rotate() {
            Ok(token) => json!({ "ok": true, "token": token }),
            Err(e) => json!({ "ok": false, "error": e }),
        },
        // 使用有效期续期（PF v1.4 7.4.1）：重置该消费端匹配条目的墙钟起点（allow renew）
        Some("allow_renew") => {
            let (Some(peer), Some(proto), Some(target)) = (
                v.get("peer").and_then(|x| x.as_str()),
                v.get("proto").and_then(|x| x.as_str()),
                v.get("target").and_then(|x| x.as_str()),
            ) else {
                return json!({ "ok": false, "error": "缺少 peer/proto/target" });
            };
            let renewed = node.allow_renew(peer, proto, target);
            json!({ "ok": renewed > 0, "renewed": renewed })
        }
        _ => json!({ "error": "未知 op，须为 query 或 group_*" }),
    }
}
