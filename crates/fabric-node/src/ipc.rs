//! 本地 IPC 查询通道（PF v1.3 4.6.6：M2 IPC 上线，runtime.json 文件通道退役为诊断快照）
//!
//! 形态：UDS `~/.fabric/ipc.sock`（非 unix 平台无此通道）；JSON 行协议——请求一行
//! `{"op":"query"}`，应答一行 JSON（serve 进程 pid / 身份 / 端口 / 连接与会话水位 / peers
//! 视图，与 runtime.json 快照同口径）。仅本机受信面；单连接单查询，读行 5s 超时防悬挂。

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

/// 单连接：读一行请求 → 组装运行态快照应答 → 写一行应答（单查询短连接）
async fn handle_query(node: Arc<FabricNode>, stream: tokio::net::UnixStream) {
    let mut reader = tokio::io::BufReader::new(stream);
    let mut line = String::new();
    let read = tokio::time::timeout(IPC_READ_TIMEOUT, reader.read_line(&mut line)).await;
    let reply = match read {
        Ok(Ok(n)) if n > 0 => match serde_json::from_str::<serde_json::Value>(&line) {
            Ok(v) if v.get("op").and_then(|o| o.as_str()) == Some("query") => {
                let st = node.state();
                serde_json::json!({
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
                })
            }
            _ => serde_json::json!({"error": "未知请求，op 须为 query"}),
        },
        _ => return, // 读空 / 超时 / EOF：直接断开
    };
    if let Ok(mut out) = serde_json::to_string(&reply) {
        out.push('\n');
        let _ = reader.get_mut().write_all(out.as_bytes()).await;
    }
}
