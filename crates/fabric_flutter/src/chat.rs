//! chat 绑定包（plan 批次②步骤1）：`/peercap/chat/1.0.0` 上层会话转换器 + Rust→Dart 消息流。
//!
//! 协议（PF v1.6 §8.7.1）：DATA payload = `[len u32 LE][JSON {"msgId","ts","text"}]`，
//! 双端对称；非法信封静默丢弃 + 违规计数（不断连）；CLOSE/EOM 或子流关闭 = 会话结束。
//! Gate target 恒为 `*`（Gate target 表）；chat_send 复用既有会话（含对端拨入的），
//! 否则反查地址拨号建会话。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use fabric::{
    short_id_of, Converter, FabricError, Frame, FrameCodec, FrameKind, Limits, PeerId, Registry,
    SessionCtx, SessionIo, SessionStats,
};
use futures::{SinkExt, StreamExt};
use tokio_util::codec::{FramedRead, FramedWrite};

use crate::bus::Bus;
use crate::frb_generated::StreamSink;

/// 协议名（上层 chat Converter 注册名；Gate target 表 chat='*'）
pub const CHAT_PROTO: &str = "/peercap/chat/1.0.0";

/// 出站拨号/会话建立超时
const DIAL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// 一条聊天消息事件（CHAT_BUS 承载；from = 发送方设备代码）
#[derive(Debug, Clone)]
pub struct ChatMsgEvent {
    /// 发送方设备代码（short id）
    pub from: String,
    /// 原文（不转义不加工）
    pub text: String,
    /// 发送方时间戳（Unix 毫秒）
    pub ts: i64,
}

/// 消息事件总线（进程级：本端 api 与对端拨入转换器共用，from 字段区分来源）
static CHAT_BUS: OnceLock<Bus<ChatMsgEvent>> = OnceLock::new();
/// 全局 chat 转换器句柄（init 注册时存入；chat_send 会话复用/拨号路径使用）
static CHAT_STATE: OnceLock<Arc<ChatConverter>> = OnceLock::new();

/// 会话表条目：写半部 + 表内存活标记（读循环退出时移除）
pub struct ChatSession {
    writer: tokio::sync::Mutex<FramedWrite<tokio::io::WriteHalf<fabric::RawStream>, FrameCodec>>,
}

/// chat 转换器：会话表 + 拨号串行化 + Gate 撤回强拆信号
pub struct ChatConverter {
    /// 会话表（key = 对端设备代码；发送/拨入两个方向共用一张表）
    sessions: Mutex<HashMap<String, Arc<ChatSession>>>,
    /// 拨号串行化（防并发 chat_send 双拨对端产生双会话）
    dial_guard: tokio::sync::Mutex<()>,
    /// session_id → 强拆信号（abort 钩子，Gate 周期复核撤回时通知读循环退出）
    aborts: Mutex<HashMap<String, Arc<tokio::sync::Notify>>>,
}

impl ChatConverter {
    /// （frb ignore：Dart 面只经顶层 chat_send 操作，实例方法不跨 FFI）
    #[flutter_rust_bridge::frb(ignore)]
    pub fn new() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            dial_guard: tokio::sync::Mutex::new(()),
            aborts: Mutex::new(HashMap::new()),
        }
    }

    /// 会话表查询（测试断言复用语义 + chat_send 双检）
    #[flutter_rust_bridge::frb(ignore)]
    pub fn has_session(&self, peer_short: &str) -> bool {
        self.sessions.lock().unwrap().contains_key(peer_short)
    }

    /// 发送一条文本（仅复用既有会话；无会话报错——拨号由 chat_send 承担）。
    /// 每条独立 DATA 帧不带 EOM（长会话语义，PF v1.6 §8.7.1：EOM/CLOSE = 会话结束）。
    #[flutter_rust_bridge::frb(ignore)]
    pub async fn send_text(&self, peer_short: &str, text: &str) -> Result<String, FabricError> {
        let sess = self
            .sessions
            .lock()
            .unwrap()
            .get(peer_short)
            .cloned()
            .ok_or_else(|| FabricError::Config(format!("与 {peer_short} 无 chat 会话")))?;
        let msg_id = next_id("msg");
        let frame = encode_msg(&msg_id, now_millis(), text)?;
        sess.writer
            .lock()
            .await
            .send(frame)
            .await
            .map_err(|e| FabricError::Config(format!("chat 帧发送失败: {e}")))?;
        Ok(msg_id)
    }

    /// 拨号方向注册会话：writer 入表 + 读循环接管（chat_send 拨号成功后调用）。
    /// 拨号方向无调度器 ctx/abort 信号，随子流关闭自清。
    /// （frb ignore：SessionIo 非跨 FFI 类型，仅供 Rust 侧 chat_send/测试调用）
    #[flutter_rust_bridge::frb(ignore)]
    pub fn attach(self: &Arc<Self>, peer_short: &str, io: SessionIo) {
        let sess = Arc::new(ChatSession { writer: tokio::sync::Mutex::new(io.writer) });
        self.sessions
            .lock()
            .unwrap()
            .insert(peer_short.to_string(), sess);
        // 读循环接管：退出（EOM/CLOSE/断连）清会话表；违规静默（无 ctx 不计数）
        let me = self.clone();
        let peer = peer_short.to_string();
        tokio::spawn(async move {
            let _ = me.pump(peer.clone(), io.reader, None, None).await;
            me.sessions.lock().unwrap().remove(&peer);
        });
    }

    /// 读循环：DATA→信封→消息总线；CLOSE/EOM/断连结束会话；非法信封违规计数
    /// （累计 3 次断连 FR-SESS-04；无 ctx 的拨号方向仅静默丢弃不断连）。
    /// abort_sig 有值时（拨入方向）Gate 撤回强拆即退出。
    async fn pump(
        &self,
        peer_short: String,
        mut reader: FramedRead<tokio::io::ReadHalf<fabric::RawStream>, FrameCodec>,
        ctx: Option<&SessionCtx>,
        abort_sig: Option<Arc<tokio::sync::Notify>>,
    ) -> Result<(), FabricError> {
        loop {
            let item = tokio::select! {
                item = reader.next() => item,
                _ = async {
                    match &abort_sig {
                        Some(n) => n.notified().await,
                        None => std::future::pending::<()>().await,
                    }
                } => return Ok(()), // 强拆（FR-SESS-08）：会话结束
            };
            match item {
                Some(Ok(frame)) => match frame.kind {
                    FrameKind::Close => return Ok(()),
                    FrameKind::Data => {
                        // 消息送达（EOM 帧的 payload 也是最后一条消息，先送达再结束）
                        match parse_msg(&frame.payload) {
                            Ok((text, ts)) => {
                                chat_bus().publish(ChatMsgEvent {
                                    from: peer_short.clone(),
                                    text,
                                    ts,
                                });
                            }
                            Err(()) => {
                                // 非法信封：违规计数（累计 3 次断连），未达阈值静默丢弃不断连
                                if let Some(c) = ctx {
                                    if c.report_violation("chat 信封非法".into()) {
                                        return Err(FabricError::ProtocolViolation(
                                            "chat 违规累计 3 次断连（FR-SESS-04）".into(),
                                        ));
                                    }
                                }
                            }
                        }
                        if frame.is_eom() {
                            return Ok(()); // EOM = 会话结束（PF v1.6 §8.7.1）
                        }
                    }
                    _ => {} // Ping/Meta 等 chat v1 不处理，忽略
                },
                Some(Err(e)) => {
                    // 帧解码失败计违规；拨号方向（无 ctx）直接结束
                    if let Some(c) = ctx {
                        if c.report_violation(e.to_string()) {
                            return Err(FabricError::ProtocolViolation(format!(
                                "chat 违规累计 3 次断连（FR-SESS-04）: {e}"
                            )));
                        }
                        continue;
                    }
                    return Ok(());
                }
                None => return Ok(()), // 子流关闭 = 会话结束
            }
        }
    }
}

#[async_trait]
impl Converter for ChatConverter {
    fn proto(&self) -> &str {
        CHAT_PROTO
    }

    fn describe(&self) -> String {
        "chat 文本通道（上层应用协议，绑定包承载，PF v1.6 §8.7.1）".into()
    }

    /// 拨入会话：身份解析 → aborts/会话表登记 → 读循环 → 退出双清。
    /// open 返回即会话结束（converter.rs:111-124 契约）。
    async fn open(&self, ctx: SessionCtx, io: SessionIo) -> Result<(), FabricError> {
        // from = 对端设备代码（解析失败回退原文，测试 duplex 用例依赖该 fallback）
        let from = short_id_of(ctx.peer.as_str())
            .unwrap_or_else(|| ctx.peer.as_str().to_string());
        let notify = Arc::new(tokio::sync::Notify::new());
        self.aborts
            .lock()
            .unwrap()
            .insert(ctx.session_id.to_string(), notify.clone());
        let sess = Arc::new(ChatSession { writer: tokio::sync::Mutex::new(io.writer) });
        self.sessions.lock().unwrap().insert(from.clone(), sess);
        let ret = self.pump(from.clone(), io.reader, Some(&ctx), Some(notify)).await;
        // 退出双清：会话表 + abort 信号表
        self.sessions.lock().unwrap().remove(&from);
        self.aborts.lock().unwrap().remove(&ctx.session_id.to_string());
        ret
    }

    /// Gate 撤回/本地拆除强拆（FR-SESS-08）：通知读循环退出
    fn abort(&self, session_id: &str) {
        if let Some(n) = self.aborts.lock().unwrap().get(session_id) {
            n.notify_one();
        }
    }
}

/// 进程级消息总线句柄（pub(crate)：api.rs subscribe 转发与本模块共用）
pub(crate) fn chat_bus() -> &'static Bus<ChatMsgEvent> {
    CHAT_BUS.get_or_init(|| Bus::new(256))
}

/// 全局转换器句柄（init 注册；未 init 报错）
fn chat_state() -> anyhow::Result<Arc<ChatConverter>> {
    CHAT_STATE
        .get()
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("基座节点未初始化，请先调用 init"))
}

/// init 注册入口（api.rs init_with_ports 装配时调用）
pub(crate) fn init_state(conv: Arc<ChatConverter>, registry: &mut Registry) -> anyhow::Result<()> {
    registry
        .register(conv.clone())
        .map_err(|e| anyhow::anyhow!("chat 转换器注册失败: {e}"))?;
    let _ = CHAT_STATE.set(conv);
    Ok(())
}

/// 测试与 Rust 侧消费钩子（Dart 走 subscribe_chat_events 流）
#[flutter_rust_bridge::frb(ignore)]
pub fn subscribe_chat_bus(
) -> anyhow::Result<tokio::sync::broadcast::Receiver<ChatMsgEvent>> {
    Ok(chat_bus().subscribe())
}

/// Dart 侧消息流（OS 线程阻塞转发，api.rs subscribe_events 同款模式）
pub fn subscribe_chat_events(sink: StreamSink<ChatMsgEvent>) -> anyhow::Result<()> {
    let mut rx = subscribe_chat_bus()?;
    std::thread::spawn(move || loop {
        match rx.blocking_recv() {
            Ok(ev) => {
                let _ = sink.add(ev);
            }
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
        }
    });
    Ok(())
}

/// 发送一条聊天文本（复用既有会话，含对端拨入的；否则反查地址拨号建会话）
pub async fn chat_send(short_id: String, text: String) -> anyhow::Result<String> {
    let conv = chat_state()?;
    // 快路径：会话已在（对端拨入或此前拨出的）
    if conv.has_session(&short_id) {
        return Ok(conv.send_text(&short_id, &text).await?);
    }
    // 拨号路径（串行化防并发双拨产生双会话）；双检防等待期间另一请求已建会话
    let _guard = conv.dial_guard.lock().await;
    if conv.has_session(&short_id) {
        return Ok(conv.send_text(&short_id, &text).await?);
    }
    let node = crate::api::node()?;
    let addr = crate::api::peer_addr_of(&node, &short_id, DIAL_TIMEOUT).await?;
    let io = node.open_tunnel_stream(&addr, CHAT_PROTO, "*", DIAL_TIMEOUT).await?;
    conv.attach(&short_id, io);
    Ok(conv.send_text(&short_id, &text).await?)
}

/// 会话表查询（未 init 报错）
pub fn chat_has_session(short_id: String) -> anyhow::Result<bool> {
    Ok(chat_state()?.has_session(&short_id))
}

// ---------- 信封与 id 工具 ----------

static ID_SEQ: AtomicU64 = AtomicU64::new(0);

/// 当前 Unix 毫秒（信封 ts 字段）
fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

/// uuid 形态 id（时间纳秒 + 进程内序号；不引入 uuid 依赖）
fn next_id(prefix: &str) -> String {
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("{prefix}:{n:x}-{}", ID_SEQ.fetch_add(1, Ordering::Relaxed))
}

/// 编码 chat 信封 DATA 帧：`[len u32 LE][JSON {"msgId","ts","text"}]`（PF v1.6 §8.7.1）
pub(crate) fn encode_msg(msg_id: &str, ts: i64, text: &str) -> Result<Frame, FabricError> {
    let body = serde_json::json!({"msgId": msg_id, "ts": ts, "text": text}).to_string();
    let mut payload = Vec::with_capacity(4 + body.len());
    payload.extend_from_slice(&(body.len() as u32).to_le_bytes());
    payload.extend_from_slice(body.as_bytes());
    Frame::new(FrameKind::Data, 0, payload)
        .map_err(|e| FabricError::Config(format!("chat 帧构造失败: {e}")))
}

/// 解码 chat 信封；len 严格匹配（信封自校验），失败由调用方按违规处理
pub(crate) fn parse_msg(payload: &[u8]) -> Result<(String, i64), ()> {
    if payload.len() < 4 {
        return Err(());
    }
    let len = u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]) as usize;
    if len != payload.len() - 4 {
        return Err(());
    }
    let v: serde_json::Value = serde_json::from_slice(&payload[4..]).map_err(|_| ())?;
    let text = v.get("text").ok_or(())?.as_str().ok_or(())?.to_string();
    let ts = v.get("ts").ok_or(())?.as_i64().ok_or(())?;
    Ok((text, ts))
}

/// 会话上下文构造（duplex 测试共用；peer 不合法时 short_id_of 走 fallback）
#[flutter_rust_bridge::frb(ignore)]
pub fn test_ctx(peer: &str, proto: &str, params: &str) -> SessionCtx {
    SessionCtx {
        session_id: 1,
        peer: PeerId::new(peer.to_string()),
        proto: proto.to_string(),
        params: params.to_string(),
        limits: Limits::default(),
        stats: Arc::new(SessionStats::default()),
        on_violation: None,
    }
}
