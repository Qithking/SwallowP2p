//! MqttGw —— MQTT broker 受控访问网关（PF v1.2 §6.9 / FR-CONV-09，协议名 /peercap/mqtt/1.0.0）
//!
//! 对端以 MQTT 3.1.1 客户端经子流接入，本机侧以伪装客户端连真实 broker：
//! - CONNECT client_id 强制改写为 `fabric-<会话ID低32位hex8>`（防对端自选 ID 冒充他人）
//! - PUB/SUB 双白名单（MQTT 规范 `+`/`#` 通配语义，`#` 仅末层独占段；`$SYS` 等保留前缀默认拒绝）；
//!   订阅 filter 以"字面主题"与白名单规则匹配（保守近似：W=`logs/+/temp` 拒 F=`logs/#`）
//! - QoS 上限 1（PUBLISH qos=2 直接断连）；PUBLISH 速率限速（rpm 滑窗，0 = 不限）
//! - RETAIN/DUP/QoS 位随报文保留转发（"RETAIN 转发打标"口径：不修改，由订阅侧 ACL 管控）
//! - broker → 对端方向纯透传（订阅时已白名单管控，数据面零过滤）
//!
//! 错误段位：MQTT-001 连接类（首包非 CONNECT / CONNECT 解析失败 / broker 连接失败）、
//! MQTT-002 主题白名单拒绝（违规上报，达治理上限断连）、MQTT-003 QoS 超限（直接断连）。
//!
//! 注册口径：broker 是部署参数；MqttGw 纳入 Registry::builtin()（default 配置：发布/订阅
//! 白名单空=全拒，保持默认拒绝语义）；需定制 broker/白名单的部署方用 MqttGw::new(cfg)
//! 显式构造注册。本机出站仅连接 broker 一个部署期锁定的目标。

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::{abort_register, abort_trigger, abort_unregister, AbortSignal, RateGate, RateWindow, SessionGuard};
use crate::converter::{Converter, Limits, SessionCtx, SessionIo};
use crate::error::FabricError;
use crate::frame::{Frame, FrameKind, MAX_PAYLOAD_BYTES};

/// MqttGw 配置（PF 6.9：上层/部署方注入；default 白名单空=全拒，纳入 builtin 保持默认拒绝语义）
#[derive(Debug, Clone)]
pub struct MqttGwConfig {
    /// 真实 broker 地址 host:port（部署参数）
    pub broker: String,
    /// 发布白名单（MQTT 通配语义；空 = 全拒）
    pub pub_topics: Vec<String>,
    /// 订阅白名单（MQTT 通配语义；空 = 全拒）
    pub sub_topics: Vec<String>,
    /// PUBLISH 速率上限（条/窗口；0 = 不限）
    pub rpm: u32,
    /// 速率窗口时长
    pub rate_window: Duration,
    /// broker 连接超时
    pub connect_timeout: Duration,
    /// 会话限额
    pub limits: Limits,
}

impl Default for MqttGwConfig {
    fn default() -> Self {
        Self {
            broker: "127.0.0.1:1883".into(),
            pub_topics: Vec::new(),
            sub_topics: Vec::new(),
            rpm: 0,
            rate_window: Duration::from_secs(60),
            connect_timeout: Duration::from_secs(10),
            limits: Limits::default(),
        }
    }
}

pub struct MqttGw {
    cfg: MqttGwConfig,
    window: tokio::sync::Mutex<RateWindow>,
    active: Arc<std::sync::atomic::AtomicUsize>,
    aborts: super::AbortMap,
}

impl MqttGw {
    pub fn new(cfg: MqttGwConfig) -> Self {
        let window = tokio::sync::Mutex::new(RateWindow::new(cfg.rpm, cfg.rate_window));
        Self {
            cfg,
            window,
            active: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            aborts: Default::default(),
        }
    }
}

/// 对端/broker 接收缓冲硬上限（8 MiB，与 HTTP 网关请求体上限同口径）：
/// 恶意超大报文持续累积超限按协议违规断连（防内存被撑爆）
/// （设计预留常量，接收缓冲接线后启用）
const MQTT_RECV_BUF_MAX: usize = 8 * 1024 * 1024;

// ---------- MQTT 3.1.1 最小编解码（手写；仅覆盖网关透传所需报文形态） ----------

/// MQTT 报文编码畸形（varint 续位超 4 字节 / 剩余长度非法）——协议违规语义。
/// 以显式错误类型替代 `()`，满足 clippy::result_unit_err（pub 解析面），
/// 并让"畸形(Err)"与"字节不足(Ok(None))"在类型层可区分。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[doc(hidden)]
pub struct MalformedPacket;

/// 剩余长度 varint 解码：Ok(Some((值, 消费字节数))) = 完整；
/// Ok(None) = 字节不足（跨帧 varint，等待后续数据）；Err(MalformedPacket) = 4 字节仍续位，编码畸形
/// （fuzz 暴露）剩余长度 varint 解码。生产逻辑不变，仅为 cargo-fuzz 目标提供公开解析面。
#[doc(hidden)]
pub fn decode_varint(buf: &[u8]) -> Result<Option<(u32, usize)>, MalformedPacket> {
    let mut v: u32 = 0;
    let mut mul: u32 = 1;
    for i in 0..4 {
        // 字节不足属"跨帧等待"，不得与畸形混淆（仅畸形才计协议违规）
        let Some(&b) = buf.get(i) else { return Ok(None) };
        v += (b & 0x7F) as u32 * mul;
        if b & 0x80 == 0 {
            return Ok(Some((v, i + 1)));
        }
        mul *= 128;
    }
    Err(MalformedPacket)
}

/// 剩余长度 varint 编码
fn encode_varint(mut v: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(4);
    loop {
        let b = (v % 128) as u8;
        v /= 128;
        if v > 0 {
            out.push(b | 0x80);
        } else {
            out.push(b);
            break;
        }
    }
    out
}

/// MQTT 字符串（u16 BE 字节长度 + UTF-8）：返回 (字符串, 新偏移)
fn decode_str(buf: &[u8], off: usize) -> Option<(String, usize)> {
    if buf.len() < off + 2 {
        return None;
    }
    let n = u16::from_be_bytes([buf[off], buf[off + 1]]) as usize;
    let s = std::str::from_utf8(buf.get(off + 2..off + 2 + n)?).ok()?;
    Some((s.to_string(), off + 2 + n))
}

/// MQTT 字符串编码
fn encode_str(s: &str) -> Vec<u8> {
    let mut out = (s.len() as u16).to_be_bytes().to_vec();
    out.extend_from_slice(s.as_bytes());
    out
}

/// 从累积缓冲提取一个完整报文（已从缓冲移除）：
/// Ok(Some((byte1, body))) = 完整；Ok(None) = 不完整等待；Err(MalformedPacket) = 剩余长度编码畸形（协议违规）
/// （fuzz 暴露）从累积缓冲提取完整报文。生产逻辑不变，仅为 cargo-fuzz 目标提供公开解析面。
#[doc(hidden)]
pub fn extract_packet(buf: &mut Vec<u8>) -> Result<Option<(u8, Vec<u8>)>, MalformedPacket> {
    if buf.len() < 2 {
        return Ok(None);
    }
    let b1 = buf[0];
    let (rl, hdr) = match decode_varint(&buf[1..]) {
        Ok(Some(v)) => v,
        Ok(None) => return Ok(None), // varint 跨帧字节不足：等待补齐，不断连
        Err(_) => return Err(MalformedPacket),   // 4 字节续位：编码畸形，协议违规
    };
    let total = 1 + hdr + rl as usize;
    if buf.len() < total {
        return Ok(None);
    }
    let body = buf[1 + hdr..total].to_vec();
    buf.drain(..total);
    Ok(Some((b1, body)))
}

/// 报文重组：byte1 + varint(剩余长度) + body（broker → 对端透传用）
fn packet_bytes(byte1: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![byte1];
    out.extend(encode_varint(body.len() as u32));
    out.extend_from_slice(body);
    out
}

/// CONNECT 可变头布局：协议名(2+4) + level(1) + flags(1) + keepalive(2) + client_id(2+n) + 尾段
/// client_id 强制改写（PF 6.9 防冒充）；协议名/级别/flags/keepalive 与 will 等尾段原样保留
fn rewrite_connect(body: &[u8], new_id: &str) -> Option<Vec<u8>> {
    if body.len() < 12 {
        return None;
    }
    let cid_len = u16::from_be_bytes([body[10], body[11]]) as usize;
    if body.len() < 12 + cid_len {
        return None;
    }
    let mut out = body[..10].to_vec();
    out.extend(encode_str(new_id));
    out.extend_from_slice(&body[12 + cid_len..]);
    Some(out)
}

/// SUBSCRIBE body：pid(2) + [(filter, qos)]*（至少一条，MQTT 规范）
/// （fuzz 暴露）SUBSCRIBE body 解析。生产逻辑不变，仅为 cargo-fuzz 目标提供公开解析面。
#[doc(hidden)]
pub fn parse_subscribe(body: &[u8]) -> Option<(u16, Vec<(String, u8)>)> {
    if body.len() < 3 {
        return None;
    }
    let pid = u16::from_be_bytes([body[0], body[1]]);
    let mut off = 2;
    let mut subs = Vec::new();
    while off < body.len() {
        let (f, n) = decode_str(body, off)?;
        off = n;
        let qos = *body.get(off)?;
        off += 1;
        subs.push((f, qos));
    }
    (!subs.is_empty()).then_some((pid, subs))
}

/// UNSUBSCRIBE body：pid(2) + filter*（至少一条）
/// （fuzz 暴露）UNSUBSCRIBE body 解析。生产逻辑不变，仅为 cargo-fuzz 目标提供公开解析面。
#[doc(hidden)]
pub fn parse_unsubscribe(body: &[u8]) -> Option<(u16, Vec<String>)> {
    if body.len() < 3 {
        return None;
    }
    let pid = u16::from_be_bytes([body[0], body[1]]);
    let mut off = 2;
    let mut fs = Vec::new();
    while off < body.len() {
        let (f, n) = decode_str(body, off)?;
        off = n;
        fs.push(f);
    }
    (!fs.is_empty()).then_some((pid, fs))
}

/// PUBLISH body：topic(2+n) + [pid(2)](qos>0) + payload；返回 (topic, qos)
/// （fuzz 暴露）PUBLISH body 解析。生产逻辑不变，仅为 cargo-fuzz 目标提供公开解析面。
#[doc(hidden)]
pub fn parse_publish(byte1: u8, body: &[u8]) -> Option<(String, u8)> {
    let (topic, _) = decode_str(body, 0)?;
    Some((topic, (byte1 >> 1) & 0b11))
}

/// SUBACK：byte1=0x90 + varint + pid + 逐主题授予码（0x80 = 拒绝）
fn make_suback(pid: u16, codes: &[u8]) -> Vec<u8> {
    let mut body = pid.to_be_bytes().to_vec();
    body.extend_from_slice(codes);
    packet_bytes(0x90, &body)
}

/// UNSUBACK：byte1=0xB0 + varint + pid
fn make_unsuback(pid: u16) -> Vec<u8> {
    packet_bytes(0xB0, &pid.to_be_bytes())
}

/// MQTT 通配匹配（PF 6.9：规范 `+`/`#` 语义；`#` 仅末层独占段且含父层本身，如 "a/#" 匹配 "a"）
fn mq_match(pattern: &str, topic: &str) -> bool {
    let p: Vec<&str> = pattern.split('/').collect();
    let t: Vec<&str> = topic.split('/').collect();
    for i in 0..p.len() {
        match p[i] {
            "#" if i == p.len() - 1 => return i <= t.len(),
            "#" => return false, // 非末层 # 不合法（valid_filter 已拒，双保险）
            "+" => {
                if i >= t.len() {
                    return false; // + 必须占一段
                }
            }
            seg => {
                if i >= t.len() || t[i] != seg {
                    return false;
                }
            }
        }
    }
    p.len() == t.len()
}

/// 订阅过滤器合法性（PF 6.9）：非空、不以 '$' 保留前缀开头、'#' 仅末段独占、'+' 独占段
fn valid_filter(f: &str) -> bool {
    if f.is_empty() || f.starts_with('$') {
        return false;
    }
    let segs: Vec<&str> = f.split('/').collect();
    for (i, seg) in segs.iter().enumerate() {
        let s = *seg;
        if s.contains('#') && !(s == "#" && i == segs.len() - 1) {
            return false;
        }
        if s.contains('+') && s != "+" {
            return false;
        }
    }
    true
}

/// 白名单核对：规则（可含 +/#）按 MQTT 通配语义匹配 needle。
/// 订阅时 needle = filter 本身（字面主题，保守近似不判定 filter 展开后的覆盖关系）。
fn wl_hit(rules: &[String], needle: &str) -> bool {
    rules.iter().any(|r| mq_match(r, needle))
}

#[async_trait]
impl Converter for MqttGw {
    fn proto(&self) -> &str {
        "/peercap/mqtt/1.0.0"
    }

    fn describe(&self) -> String {
        format!(
            "MqttGw broker={} pub={:?} sub={:?} rpm={}",
            self.cfg.broker, self.cfg.pub_topics, self.cfg.sub_topics, self.cfg.rpm
        )
    }

    async fn open(&self, ctx: SessionCtx, io: SessionIo) -> Result<(), FabricError> {
        // 并发会话上限（MQTT-001 会话超限）
        let _guard = SessionGuard::acquire(&self.active, self.cfg.limits.max_sessions, "MQTT")?;
        let sid = ctx.session_id.to_string();
        let sig = abort_register(&self.aborts, &sid);
        let r = self.run(ctx, io, sig).await;
        abort_unregister(&self.aborts, &sid);
        r
    }

    fn abort(&self, session_id: &str) {
        abort_trigger(&self.aborts, session_id);
    }
}

impl MqttGw {
    async fn run(
        &self,
        ctx: SessionCtx,
        mut io: SessionIo,
        abort_sig: AbortSignal,
    ) -> Result<(), FabricError> {
        let idle = ctx.limits.idle_timeout;
        // 连接真实 broker（部署参数；失败即 MQTT-001）
        let mut broker = match tokio::time::timeout(
            self.cfg.connect_timeout,
            TcpStream::connect(&self.cfg.broker),
        )
        .await
        {
            Err(_) => {
                return Err(FabricError::Mqtt(format!(
                    "MQTT-001 broker 连接超时: {}",
                    self.cfg.broker
                )))
            }
            Ok(Err(e)) => {
                return Err(FabricError::Mqtt(format!(
                    "MQTT-001 broker 连接失败 {}: {e}",
                    self.cfg.broker
                )))
            }
            Ok(Ok(s)) => s,
        };
        let rate = RateGate::new(ctx.limits.bandwidth_bps);
        let mut peer_buf: Vec<u8> = Vec::new();
        let mut bro_buf: Vec<u8> = Vec::new();
        let mut first = true;
        loop {
            let mut rbuf = [0u8; 16 * 1024];
            tokio::select! {
                _ = abort_sig.notified() => return Ok(()),
                // 对端方向：DATA 帧 payload 累积（字节流视角，不依赖帧边界）
                frame = tokio::time::timeout(idle, io.reader.next()) => match frame {
                    Err(_) => return Ok(()), // 空闲超时结束会话
                    Ok(None) => return Ok(()), // 对端关闭
                    Ok(Some(Err(e))) => {
                        // 帧解码失败计协议违规（FR-SESS-04）；达上限断连
                        if ctx.report_violation(e.to_string()) {
                            return Err(FabricError::ProtocolViolation(e.to_string()));
                        }
                        continue;
                    }
                    Ok(Some(Ok(f))) => match f.kind {
                        FrameKind::Close => return Ok(()),
                        FrameKind::Data => {
                            ctx.stats.add_rx(f.payload.len() as u64);
                            peer_buf.extend_from_slice(&f.payload);
                            // 接收缓冲硬上限：恶意超大报文累积超限按协议违规断连
                            if peer_buf.len() > MQTT_RECV_BUF_MAX {
                                return Err(FabricError::ProtocolViolation(
                                    "NET-003 MQTT 接收缓冲超限（对端报文累积 > 8 MiB）".into(),
                                ));
                            }
                        }
                        _ => {} // ACK/PING 无对位
                    },
                },
                // broker 方向：原始字节累积
                n = tokio::time::timeout(idle, broker.read(&mut rbuf)) => match n {
                    Err(_) => return Ok(()),
                    Ok(Err(_)) | Ok(Ok(0)) => {
                        return Err(FabricError::Mqtt("MQTT-001 broker 连接中断".into()))
                    }
                    Ok(Ok(n)) => {
                        bro_buf.extend_from_slice(&rbuf[..n]);
                        // broker 方向同样设缓冲硬上限（防累积超限）
                        if bro_buf.len() > MQTT_RECV_BUF_MAX {
                            return Err(FabricError::ProtocolViolation(
                                "NET-003 MQTT broker 接收缓冲超限（累积 > 8 MiB）".into(),
                            ));
                        }
                    }
                },
            }
            // 对端报文逐包处理（违规断连 / 白名单拒绝不转发 / 合规转发 broker）
            loop {
                let (b1, body) = match extract_packet(&mut peer_buf) {
                    Err(_) => {
                        return Err(FabricError::ProtocolViolation(
                            "NET-003 MQTT 剩余长度编码畸形".into(),
                        ))
                    }
                    Ok(None) => break,
                    Ok(Some(p)) => p,
                };
                let ptype = b1 >> 4;
                // 首包必须 CONNECT（改写 client_id 后转发）
                if first {
                    if ptype != 1 {
                        return Err(FabricError::Mqtt("MQTT-001 首包必须为 CONNECT".into()));
                    }
                    first = false;
                    let new_id = format!("fabric-{:08x}", ctx.session_id as u32);
                    let Some(new_body) = rewrite_connect(&body, &new_id) else {
                        return Err(FabricError::Mqtt("MQTT-001 CONNECT 报文解析失败".into()));
                    };
                    if broker.write_all(&packet_bytes(b1, &new_body)).await.is_err() {
                        return Err(FabricError::Mqtt("MQTT-001 broker 连接中断".into()));
                    }
                    continue;
                }
                match ptype {
                    1 => {
                        return Err(FabricError::ProtocolViolation(
                            "NET-003 CONNECT 后不得重复 CONNECT".into(),
                        ))
                    }
                    8 => {
                        // SUBSCRIBE：任一 filter 非法/不在白名单 → 不转发 broker，
                        // 本地回 SUBACK（失败项 0x80）+ 违规上报；合规原样转发
                        let Some((pid, subs)) = parse_subscribe(&body) else {
                            return Err(FabricError::ProtocolViolation(
                                "NET-003 SUBSCRIBE 解析失败".into(),
                            ));
                        };
                        let mut codes = Vec::with_capacity(subs.len());
                        let mut denied = Vec::new();
                        for (f, q) in &subs {
                            if valid_filter(f) && wl_hit(&self.cfg.sub_topics, f) {
                                codes.push((*q).min(1)); // 授予不超过 QoS 上限
                            } else {
                                codes.push(0x80);
                                denied.push(f.clone());
                            }
                        }
                        if denied.is_empty() {
                            // 转发前把各 filter 请求 QoS 钳制为 min(qos,1)（与本地 SUBACK
                            // 授予口径一致）：qos=2 会被 broker 授予 exactly-once，后续
                            // PUBREC/PUBREL 在本端 parse 被当未知报文导致断连
                            let mut clamped = pid.to_be_bytes().to_vec();
                            for (f, q) in &subs {
                                clamped.extend(encode_str(f));
                                clamped.push((*q).min(1));
                            }
                            if broker.write_all(&packet_bytes(b1, &clamped)).await.is_err() {
                                return Err(FabricError::Mqtt("MQTT-001 broker 连接中断".into()));
                            }
                        } else {
                            // 本地合成响应：单 DATA 帧 + EOM（完整报文一帧承载）
                            let f = Frame::new(
                                FrameKind::Data,
                                crate::frame::FLAG_EOM,
                                make_suback(pid, &codes),
                            )?;
                            if io.writer.send(f).await.is_err() {
                                return Ok(()); // 对端关闭
                            }
                            if ctx.report_violation(format!(
                                "MQTT-002 订阅 filter 不在白名单: {denied:?}"
                            )) {
                                return Err(FabricError::Mqtt(
                                    "MQTT-002 订阅白名单拒绝（达治理上限）".into(),
                                ));
                            }
                        }
                    }
                    10 => {
                        // UNSUBSCRIBE：任一 filter 非法/不在白名单 → 整包不转发
                        //（UNSUBACK 无逐项失败码），本地回 UNSUBACK + 违规上报
                        let Some((pid, fs)) = parse_unsubscribe(&body) else {
                            return Err(FabricError::ProtocolViolation(
                                "NET-003 UNSUBSCRIBE 解析失败".into(),
                            ));
                        };
                        if fs.iter().all(|f| valid_filter(f) && wl_hit(&self.cfg.sub_topics, f)) {
                            if broker.write_all(&packet_bytes(b1, &body)).await.is_err() {
                                return Err(FabricError::Mqtt("MQTT-001 broker 连接中断".into()));
                            }
                        } else {
                            let f = Frame::new(
                                FrameKind::Data,
                                crate::frame::FLAG_EOM,
                                make_unsuback(pid),
                            )?;
                            if io.writer.send(f).await.is_err() {
                                return Ok(());
                            }
                            if ctx.report_violation("MQTT-002 退订 filter 不在白名单".into()) {
                                return Err(FabricError::Mqtt(
                                    "MQTT-002 退订白名单拒绝（达治理上限）".into(),
                                ));
                            }
                        }
                    }
                    3 => {
                        // PUBLISH：QoS 上限 1（qos=2 直接断连）；保留前缀/通配/白名单外拒绝
                        let qos = (b1 >> 1) & 0b11;
                        if qos > 1 {
                            return Err(FabricError::Mqtt(
                                "MQTT-003 PUBLISH QoS 超上限（仅 0/1）".into(),
                            ));
                        }
                        let Some((topic, _)) = parse_publish(b1, &body) else {
                            return Err(FabricError::ProtocolViolation(
                                "NET-003 PUBLISH 解析失败".into(),
                            ));
                        };
                        let denied = topic.starts_with('$')
                            || topic.contains('+')
                            || topic.contains('#')
                            || !wl_hit(&self.cfg.pub_topics, &topic);
                        if denied {
                            if ctx.report_violation(format!(
                                "MQTT-002 发布主题不在白名单: {topic}"
                            )) {
                                return Err(FabricError::Mqtt(
                                    "MQTT-002 发布白名单拒绝（达治理上限）".into(),
                                ));
                            }
                        } else {
                            // 消息速率限速（0 = 不限）+ 字节限速（机制层令牌桶）
                            if self.cfg.rpm > 0 {
                                self.window.lock().await.acquire().await;
                            }
                            rate.take(body.len()).await;
                            if broker.write_all(&packet_bytes(b1, &body)).await.is_err() {
                                return Err(FabricError::Mqtt("MQTT-001 broker 连接中断".into()));
                            }
                        }
                    }
                    4 | 12 => {
                        // PUBACK / PINGREQ 透传
                        if broker.write_all(&packet_bytes(b1, &body)).await.is_err() {
                            return Err(FabricError::Mqtt("MQTT-001 broker 连接中断".into()));
                        }
                    }
                    14 => {
                        // DISCONNECT：透传后结束会话（MQTT 规范：随后关闭连接）
                        let _ = broker.write_all(&packet_bytes(b1, &body)).await;
                        return Ok(());
                    }
                    _ => {
                        // CONNACK/SUBACK/PUBREC 等为 broker → client 方向，客户端不得发送
                        return Err(FabricError::ProtocolViolation(
                            "NET-003 非客户端方向报文".into(),
                        ));
                    }
                }
            }
            // broker → 对端：纯透传（订阅侧已白名单管控）；大报文按 1 MiB 帧上限分片
            loop {
                let (b1, body) = match extract_packet(&mut bro_buf) {
                    Err(_) => {
                        return Err(FabricError::ProtocolViolation(
                            "NET-003 MQTT 剩余长度编码畸形".into(),
                        ))
                    }
                    Ok(None) => break,
                    Ok(Some(p)) => p,
                };
                let bytes = packet_bytes(b1, &body);
                let mut chunks = bytes.chunks(MAX_PAYLOAD_BYTES).peekable();
                while let Some(c) = chunks.next() {
                    let flags = if chunks.peek().is_none() { crate::frame::FLAG_EOM } else { 0 };
                    ctx.stats.add_tx(c.len() as u64);
                    rate.take(c.len()).await;
                    let f = Frame::new(FrameKind::Data, flags, c.to_vec())?;
                    if io.writer.send(f).await.is_err() {
                        return Ok(()); // 对端关闭
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::converter::SessionStats;
    use crate::frame::FrameCodec;
    use crate::peer::PeerId;
    use std::net::SocketAddr;
    use std::sync::Mutex;
    use tokio_util::codec::{FramedRead, FramedWrite};

    /// 读取 CONNECT 内 client_id（offset 10 起，仅测试用）
    fn connect_client_id(body: &[u8]) -> Option<String> {
        Some(decode_str(body, 10)?.0)
    }

    // ---------- 纯函数 ----------

    #[test]
    fn varint_roundtrip_and_malformed() {
        for v in [0u32, 1, 127, 128, 16383, 16384, 268_435_455] {
            let enc = encode_varint(v);
            assert!(enc.len() <= 4);
            assert_eq!(decode_varint(&enc).unwrap().unwrap(), (v, enc.len()));
        }
        // 4 字节仍续位 → 畸形
        assert!(decode_varint(&[0xFF, 0xFF, 0xFF, 0xFF]).is_err());
        // 字节不足（跨帧 varint 前缀）→ Ok(None) 等待
        assert!(matches!(decode_varint(&[0x81]), Ok(None)));
        assert!(decode_varint(&[]).unwrap().is_none());
    }

    /// 跨帧 varint：大报文（剩余长度 200 = 2 字节 varint）被帧边界切在 varint 中间，
    /// 须等待补齐而非误判畸形断连（P1-1 回归）
    #[test]
    fn extract_packet_varint_across_frames() {
        let mut buf: Vec<u8> = vec![0x30, 0xC8]; // PUBLISH 首字节 + varint 首字节(0xC8=200%128|0x80)
        assert!(extract_packet(&mut buf).unwrap().is_none());
        let body = vec![0xABu8; 200];
        buf.push(0x01); // varint 尾字节
        buf.extend_from_slice(&body);
        let (b1, got) = extract_packet(&mut buf).unwrap().unwrap();
        assert_eq!(b1, 0x30);
        assert_eq!(got, body);
    }

    #[test]
    fn mq_match_semantics() {
        // # 仅末层：含父层本身与任意深层
        assert!(mq_match("#", "a"));
        assert!(mq_match("#", "a/b/c"));
        assert!(mq_match("a/#", "a"));
        assert!(mq_match("a/#", "a/b/c"));
        assert!(!mq_match("a/#", "b"));
        // + 单段
        assert!(mq_match("a/+/c", "a/b/c"));
        assert!(!mq_match("a/+", "a"));
        assert!(!mq_match("+", "a/b"));
        // 精确与段数
        assert!(mq_match("a/b", "a/b"));
        assert!(!mq_match("a/b", "a/b/c"));
        assert!(!mq_match("a/b", "a"));
        // 大小写敏感
        assert!(!mq_match("A/B", "a/b"));
        // 白名单规则拒非覆盖 filter（保守近似口径）
        assert!(!mq_match("logs/+/temp", "logs/#"));
    }

    #[test]
    fn valid_filter_cases() {
        assert!(valid_filter("a/b"));
        assert!(valid_filter("a/+/temp"));
        assert!(valid_filter("logs/#"));
        assert!(valid_filter("#"));
        assert!(valid_filter("+"));
        // $SYS 等保留前缀默认拒绝
        assert!(!valid_filter("$SYS/#"));
        assert!(!valid_filter("$share/g/t"));
        // 通配位置非法
        assert!(!valid_filter("a/#/b"));
        assert!(!valid_filter("a#"));
        assert!(!valid_filter("a+b"));
        assert!(!valid_filter(""));
    }

    #[test]
    fn rewrite_connect_keeps_head_and_tail() {
        // flags=0xC2（will+clean+password）：client_id 后跟 will topic/payload 尾段
        let mut body = vec![0x00, 0x04];
        body.extend(b"MQTT");
        body.push(0x04); // level
        body.push(0xC2);
        body.extend([0x00, 0x3C]); // keepalive
        body.extend(encode_str("evil-client"));
        body.extend(encode_str("will-topic"));
        body.extend([0x00, 0x03]);
        body.extend(b"abc");
        assert_eq!(connect_client_id(&body).unwrap(), "evil-client");
        let out = rewrite_connect(&body, "fabric-00000001").unwrap();
        // 协议名/level/flags/keepalive 头 10 字节不变
        assert_eq!(&out[..10], &body[..10]);
        let (cid, off) = decode_str(&out, 10).unwrap();
        assert_eq!(cid, "fabric-00000001");
        // will 尾段原样保留
        assert_eq!(&out[off..], &body[12 + 11..]);
        // 畸形形态
        assert!(rewrite_connect(&body[..8], "x").is_none());
        assert!(rewrite_connect(&body[..11], "x").is_none());
        let mut bad = body.clone();
        bad[10] = 0xFF;
        bad[11] = 0xFF; // cid 长度声明越界
        assert!(rewrite_connect(&bad, "x").is_none());
    }

    #[test]
    fn extract_packet_partial_and_malformed() {
        let pkt = packet_bytes(0x30, b"hello");
        let mut buf: Vec<u8> = Vec::new();
        buf.extend(&pkt[..3]); // 不完整
        assert!(extract_packet(&mut buf).unwrap().is_none());
        assert_eq!(buf.len(), 3); // 缓冲保留
        buf.extend_from_slice(&pkt[3..]);
        let (b1, body) = extract_packet(&mut buf).unwrap().unwrap();
        assert_eq!(b1, 0x30);
        assert_eq!(body, b"hello");
        assert!(buf.is_empty());
        // 剩余长度 4 字节续位 → 畸形
        let mut bad = vec![0x30, 0xFF, 0xFF, 0xFF, 0xFF, 0x01];
        assert!(extract_packet(&mut bad).is_err());
    }

    #[test]
    fn parse_helpers() {
        // SUBSCRIBE
        let mut body = 7u16.to_be_bytes().to_vec();
        body.extend(encode_str("t/a"));
        body.push(1);
        let (pid, subs) = parse_subscribe(&body).unwrap();
        assert_eq!(pid, 7);
        assert_eq!(subs, vec![("t/a".into(), 1)]);
        assert!(parse_subscribe(&[0x00, 0x01]).is_none()); // 无订阅项
        // UNSUBSCRIBE
        let mut body = 8u16.to_be_bytes().to_vec();
        body.extend(encode_str("t/b"));
        assert_eq!(parse_unsubscribe(&body).unwrap().0, 8);
        // PUBLISH（qos1：pid 在 topic 后）
        let mut body = encode_str("s/t");
        body.extend([0x00, 0x05]);
        body.extend(b"payload");
        assert_eq!(parse_publish(0x32, &body).unwrap(), ("s/t".into(), 1));
        assert_eq!(parse_publish(0x30, &body).unwrap().1, 0);
        // SUBACK 组包
        assert_eq!(make_suback(7, &[0, 0x80]), [0x90, 0x04, 0x00, 0x07, 0x00, 0x80]);
        assert_eq!(make_unsuback(8), [0xB0, 0x02, 0x00, 0x08]);
    }

    // ---------- 会话上下文 / 驱动 / 报文构造 ----------

    fn ctx(sid: u64) -> SessionCtx {
        SessionCtx {
            session_id: sid,
            peer: PeerId::new("12D3KooWPeer"),
            proto: "/peercap/mqtt/1.0.0".into(),
            params: String::new(),
            limits: Limits::default(),
            stats: Arc::new(SessionStats::default()),
            on_violation: None,
        }
    }

    /// 带违规记录的 ctx（回调返回 false = 不断连，段位供断言）
    fn ctx_rec(sid: u64) -> (SessionCtx, Arc<Mutex<Vec<String>>>) {
        let rec: Arc<Mutex<Vec<String>>> = Arc::default();
        let r2 = rec.clone();
        let c = SessionCtx {
            on_violation: Some(Arc::new(move |k| {
                r2.lock().unwrap().push(k);
                false
            })),
            ..ctx(sid)
        };
        (c, rec)
    }

    fn gw(broker: &str, pub_wl: &[&str], sub_wl: &[&str]) -> MqttGw {
        MqttGw::new(MqttGwConfig {
            broker: broker.into(),
            pub_topics: pub_wl.iter().map(|s| s.to_string()).collect(),
            sub_topics: sub_wl.iter().map(|s| s.to_string()).collect(),
            connect_timeout: Duration::from_secs(3),
            ..Default::default()
        })
    }

    type TestW = FramedWrite<tokio::io::WriteHalf<tokio::io::DuplexStream>, FrameCodec>;
    type TestR = FramedRead<tokio::io::ReadHalf<tokio::io::DuplexStream>, FrameCodec>;

    /// duplex 模拟对端子流，converter 后台运行
    async fn drive(
        g: MqttGw,
        c: SessionCtx,
    ) -> (TestW, TestR, tokio::task::JoinHandle<Result<(), FabricError>>) {
        let (a, b) = tokio::io::duplex(64 * 1024);
        let io = SessionIo::new(Box::new(b));
        let handle = tokio::spawn(async move { g.open(c, io).await });
        let (ar, aw) = tokio::io::split(a);
        (FramedWrite::new(aw, FrameCodec), FramedRead::new(ar, FrameCodec), handle)
    }

    fn connect_pkt(cid: &str) -> Vec<u8> {
        let mut body = vec![0x00, 0x04];
        body.extend(b"MQTT");
        body.push(0x04); // level
        body.push(0x02); // clean session
        body.extend([0x00, 0x3C]); // keepalive 60
        body.extend(encode_str(cid));
        packet_bytes(0x10, &body)
    }

    fn subscribe_pkt(pid: u16, filters: &[(&str, u8)]) -> Vec<u8> {
        let mut body = pid.to_be_bytes().to_vec();
        for (f, q) in filters {
            body.extend(encode_str(f));
            body.push(*q);
        }
        packet_bytes(0x82, &body)
    }

    fn unsubscribe_pkt(pid: u16, filters: &[&str]) -> Vec<u8> {
        let mut body = pid.to_be_bytes().to_vec();
        for f in filters {
            body.extend(encode_str(f));
        }
        packet_bytes(0xA2, &body)
    }

    fn publish_pkt(topic: &str, qos: u8, payload: &[u8]) -> Vec<u8> {
        let mut body = encode_str(topic);
        if qos > 0 {
            body.extend([0x00, 0x01]); // pid=1
        }
        body.extend(payload);
        packet_bytes(0x30 | (qos << 1), &body)
    }

    fn pingreq() -> Vec<u8> {
        packet_bytes(0xC0, &[])
    }

    fn disconnect_pkt() -> Vec<u8> {
        packet_bytes(0xE0, &[])
    }

    /// 对端发报文（测试报文均远小于 1 MiB，单 DATA 帧 EOM）
    async fn send_pkt(w: &mut TestW, pkt: &[u8]) {
        w.send(Frame::new(FrameKind::Data, crate::frame::FLAG_EOM, pkt.to_vec()).unwrap())
            .await
            .unwrap();
    }

    /// 对端读一个完整报文（DATA 帧按 EOM 收尾后 extract）
    async fn read_packet(r: &mut TestR) -> (u8, Vec<u8>) {
        let mut acc: Vec<u8> = Vec::new();
        loop {
            let f = r.next().await.unwrap().unwrap();
            assert_eq!(f.kind, FrameKind::Data);
            acc.extend_from_slice(&f.payload);
            if f.is_eom() {
                break;
            }
        }
        extract_packet(&mut acc).ok().flatten().expect("完整报文")
    }

    async fn close(w: TestW, handle: tokio::task::JoinHandle<Result<(), FabricError>>) {
        let mut w = w;
        w.send(Frame::close("test done").unwrap()).await.unwrap();
        drop(w); // 释放 writer 半边，网关读到 EOF
        handle.await.unwrap().unwrap();
    }

    // ---------- mini broker ----------

    #[derive(Default)]
    struct BroRec {
        client_id: Option<String>,
        packets: Vec<(u8, Vec<u8>)>,
    }

    /// mini broker：CONNECT 记录 client_id 回 CONNACK；SUBSCRIBE 回 SUBACK（授予请求 qos）；
    /// PUBLISH 记录（qos1 回 PUBACK）；PINGREQ 回 PINGRESP；DISCONNECT 结束。
    /// after_connack：CONNACK 后主动下发报文（测 broker → 对端透传）。
    async fn spawn_broker(after_connack: Vec<Vec<u8>>) -> (SocketAddr, Arc<Mutex<BroRec>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let rec: Arc<Mutex<BroRec>> = Arc::default();
        let inner = rec.clone();
        tokio::spawn(async move {
            let Ok((mut sock, _)) = listener.accept().await else { return };
            let mut buf = vec![0u8; 8192];
            let mut acc: Vec<u8> = Vec::new();
            loop {
                match sock.read(&mut buf).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => acc.extend_from_slice(&buf[..n]),
                }
                while let Some((b1, body)) = extract_packet(&mut acc).ok().flatten() {
                    match b1 >> 4 {
                        1 => {
                            inner.lock().unwrap().client_id = connect_client_id(&body);
                            let _ = sock.write_all(&[0x20, 0x02, 0x00, 0x00]).await;
                            for p in &after_connack {
                                let _ = sock.write_all(p).await;
                            }
                        }
                        8 => {
                            let (pid, subs) = parse_subscribe(&body).unwrap();
                            inner.lock().unwrap().packets.push((b1, body.clone()));
                            let codes: Vec<u8> = subs.iter().map(|(_, q)| *q).collect();
                            let _ = sock.write_all(&make_suback(pid, &codes)).await;
                        }
                        3 => {
                            let (topic, qos) = parse_publish(b1, &body).unwrap();
                            inner.lock().unwrap().packets.push((b1, body.clone()));
                            if qos == 1 {
                                let off = 2 + topic.len();
                                let pid = u16::from_be_bytes([body[off], body[off + 1]]);
                                let _ =
                                    sock.write_all(&packet_bytes(0x40, &pid.to_be_bytes())).await;
                            }
                        }
                        12 => {
                            let _ = sock.write_all(&[0xD0, 0x00]).await;
                        }
                        14 => return,
                        _ => {}
                    }
                }
            }
        });
        (addr, rec)
    }

    // ---------- 端到端 ----------

    /// client_id 强制改写（防冒充）+ CONNACK 透传
    #[tokio::test]
    async fn e2e_connect_rewritten_and_connack_passthrough() {
        let (addr, rec) = spawn_broker(vec![]).await;
        let g = gw(&addr.to_string(), &["s/#"], &["s/#"]);
        let (mut w, mut r, h) = drive(g, ctx(0x11223344)).await;
        send_pkt(&mut w, &connect_pkt("evil-client")).await;
        let (b1, body) = read_packet(&mut r).await;
        assert_eq!((b1, body.as_slice()), (0x20, [0x00u8, 0x00].as_slice())); // CONNACK
        let cid = rec.lock().unwrap().client_id.clone().unwrap();
        assert_eq!(cid, "fabric-11223344");
        close(w, h).await;
    }

    /// 合规订阅转发 + SUBACK（授予请求 qos）回传
    #[tokio::test]
    async fn e2e_subscribe_forward_and_suback() {
        let (addr, rec) = spawn_broker(vec![]).await;
        let g = gw(&addr.to_string(), &[], &["sensors/#"]);
        let (mut w, mut r, h) = drive(g, ctx(1)).await;
        send_pkt(&mut w, &connect_pkt("c1")).await;
        let _ = read_packet(&mut r).await; // CONNACK
        send_pkt(&mut w, &subscribe_pkt(9, &[("sensors/t", 1)])).await;
        let (b1, body) = read_packet(&mut r).await;
        assert_eq!(b1, 0x90);
        assert_eq!(body, [0x00, 0x09, 0x01]); // pid=9 授予 qos1
        assert_eq!(rec.lock().unwrap().packets.len(), 1); // SUBSCRIBE 已达 broker
        close(w, h).await;
    }

    /// SUBSCRIBE 转发前 granted QoS 钳制回归（评审①）：请求 qos=2 → 转达 broker 的
    /// SUBSCRIBE 中 qos 被钳为 1（与本地 SUBACK min(qos,1) 口径一致；否则 broker 授
    /// exactly-once 后 PUBREC/PUBREL 在本端 parse 被当未知报文断连）
    #[tokio::test]
    async fn e2e_subscribe_qos2_clamped_before_forward() {
        let (addr, rec) = spawn_broker(vec![]).await;
        let g = gw(&addr.to_string(), &[], &["sensors/#"]);
        let (mut w, mut r, h) = drive(g, ctx(11)).await;
        send_pkt(&mut w, &connect_pkt("c11")).await;
        let _ = read_packet(&mut r).await; // CONNACK
        send_pkt(&mut w, &subscribe_pkt(21, &[("sensors/t", 2)])).await;
        // broker 原样回显请求 qos 作为授予码 → 应为钳制后的 1
        let (b1, body) = read_packet(&mut r).await;
        assert_eq!(b1, 0x90);
        assert_eq!(body, [0x00, 0x15, 0x01], "SUBACK 授予应为钳制后的 qos1");
        // broker 收到的 SUBSCRIBE 中 qos 字节应为 1（而非 2）
        let pkts = rec.lock().unwrap().packets.clone();
        assert_eq!(pkts.len(), 1);
        let subs = parse_subscribe(&pkts[0].1).unwrap().1;
        assert_eq!(subs, vec![("sensors/t".into(), 1)], "转发前应钳制为 min(qos,1)");
        close(w, h).await;
    }

    /// 接收缓冲硬上限回归（评审②）：恶意对端发送"声明超大剩余长度 + 持续 DATA 帧"
    /// 使 peer_buf 累积超 8 MiB → 协议违规断连（防内存被撑爆）
    #[tokio::test]
    async fn e2e_recv_buffer_over_limit_disconnects() {
        let (addr, _) = spawn_broker(vec![]).await;
        let g = gw(&addr.to_string(), &["s/#"], &["s/#"]);
        let (mut w, _r, h) = drive(g, ctx(10)).await;
        send_pkt(&mut w, &connect_pkt("c10")).await;
        // 报文头：PUBLISH + 剩余长度声明 268435455（永不完整，数据持续留在缓冲）
        let head = vec![0x30u8, 0xFF, 0xFF, 0xFF, 0x7F];
        w.send(Frame::new(FrameKind::Data, 0, head).unwrap()).await.unwrap();
        // 持续灌 1 MiB DATA 帧，累计 9 MiB 超过上限；网关断连后发送失败即停
        let chunk = vec![0x41u8; MAX_PAYLOAD_BYTES];
        for _ in 0..9 {
            if w.send(Frame::new(FrameKind::Data, 0, chunk.clone()).unwrap()).await.is_err() {
                break; // 网关已超限断连
            }
        }
        let err = h.await.unwrap().unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("接收缓冲超限"), "got: {msg}");
    }

    /// $SYS / 白名单外订阅：本地 SUBACK 0x80、不达 broker、违规记录 MQTT-002、会话继续
    #[tokio::test]
    async fn e2e_subscribe_rejected_local_suback_session_continues() {
        let (addr, rec) = spawn_broker(vec![]).await;
        let g = gw(&addr.to_string(), &[], &["sensors/#"]);
        let (c, violations) = ctx_rec(2);
        let (mut w, mut r, h) = drive(g, c).await;
        send_pkt(&mut w, &connect_pkt("c2")).await;
        let _ = read_packet(&mut r).await;
        send_pkt(&mut w, &subscribe_pkt(11, &[("$SYS/#", 0), ("other/x", 0)])).await;
        let (b1, body) = read_packet(&mut r).await;
        assert_eq!(b1, 0x90);
        assert_eq!(body[..2], [0x00, 0x0B]); // pid=11
        assert_eq!(body[2..], [0x80, 0x80]); // 两项全拒
        assert!(rec.lock().unwrap().packets.is_empty());
        assert!(violations.lock().unwrap().iter().any(|v| v.contains("MQTT-002")));
        // 会话继续：合规订阅仍可用
        send_pkt(&mut w, &subscribe_pkt(12, &[("sensors/ok", 0)])).await;
        let (b1, body) = read_packet(&mut r).await;
        assert_eq!(b1, 0x90);
        assert_eq!(body[2], 0x00);
        close(w, h).await;
    }

    /// UNSUBSCRIBE 白名单外：本地 UNSUBACK、不达 broker
    #[tokio::test]
    async fn e2e_unsubscribe_rejected_local_unsuback() {
        let (addr, rec) = spawn_broker(vec![]).await;
        let g = gw(&addr.to_string(), &[], &["sensors/#"]);
        let (c, violations) = ctx_rec(9);
        let (mut w, mut r, h) = drive(g, c).await;
        send_pkt(&mut w, &connect_pkt("c9")).await;
        let _ = read_packet(&mut r).await;
        send_pkt(&mut w, &unsubscribe_pkt(15, &["other/x"])).await;
        let (b1, body) = read_packet(&mut r).await;
        assert_eq!((b1, body.as_slice()), (0xB0, [0x00u8, 0x0F].as_slice()));
        assert!(rec.lock().unwrap().packets.is_empty());
        assert!(violations.lock().unwrap().iter().any(|v| v.contains("MQTT-002")));
        close(w, h).await;
    }

    /// qos1 PUBLISH 转发 + PUBACK 回传（qos 位随报文保留）
    #[tokio::test]
    async fn e2e_publish_qos1_forward_and_puback() {
        let (addr, rec) = spawn_broker(vec![]).await;
        let g = gw(&addr.to_string(), &["sensors/#"], &[]);
        let (mut w, mut r, h) = drive(g, ctx(3)).await;
        send_pkt(&mut w, &connect_pkt("c3")).await;
        let _ = read_packet(&mut r).await;
        send_pkt(&mut w, &publish_pkt("sensors/t1", 1, b"hello")).await;
        let (b1, body) = read_packet(&mut r).await;
        assert_eq!(b1, 0x40); // PUBACK
        assert_eq!(body, [0x00, 0x01]); // pid=1
        let pkts = rec.lock().unwrap().packets.clone();
        assert_eq!(pkts.len(), 1);
        assert_eq!((pkts[0].0 >> 1) & 0b11, 1); // qos1 保留
        assert_eq!(parse_publish(pkts[0].0, &pkts[0].1).unwrap().0, "sensors/t1");
        close(w, h).await;
    }

    /// 白名单外 PUBLISH：违规记录、不达 broker、会话继续（PINGREQ/PINGRESP 作同步点）
    #[tokio::test]
    async fn e2e_publish_outside_wl_not_forwarded() {
        let (addr, rec) = spawn_broker(vec![]).await;
        let g = gw(&addr.to_string(), &["sensors/#"], &[]);
        let (c, violations) = ctx_rec(4);
        let (mut w, mut r, h) = drive(g, c).await;
        send_pkt(&mut w, &connect_pkt("c4")).await;
        let _ = read_packet(&mut r).await;
        send_pkt(&mut w, &publish_pkt("other/x", 0, b"x")).await;
        send_pkt(&mut w, &pingreq()).await;
        let (b1, _) = read_packet(&mut r).await;
        assert_eq!(b1, 0xD0); // PINGRESP
        assert!(rec.lock().unwrap().packets.is_empty());
        assert!(violations.lock().unwrap().iter().any(|v| v.contains("MQTT-002")));
        close(w, h).await;
    }

    /// qos2 → MQTT-003 直接断连
    #[tokio::test]
    async fn e2e_publish_qos2_disconnects_mqtt003() {
        let (addr, _) = spawn_broker(vec![]).await;
        let g = gw(&addr.to_string(), &["s/#"], &[]);
        let (mut w, _r, h) = drive(g, ctx(5)).await;
        send_pkt(&mut w, &connect_pkt("c5")).await;
        send_pkt(&mut w, &publish_pkt("s/t", 2, b"x")).await;
        let err = h.await.unwrap().unwrap_err();
        assert!(err.to_string().contains("MQTT-003"), "got: {err}");
    }

    /// 首包非 CONNECT → MQTT-001
    #[tokio::test]
    async fn e2e_first_packet_must_be_connect() {
        let (addr, _) = spawn_broker(vec![]).await;
        let g = gw(&addr.to_string(), &["s/#"], &["s/#"]);
        let (mut w, _r, h) = drive(g, ctx(6)).await;
        send_pkt(&mut w, &pingreq()).await;
        let err = h.await.unwrap().unwrap_err();
        assert!(err.to_string().contains("MQTT-001"), "got: {err}");
    }

    /// broker → 对端纯透传（CONNACK 后主动 PUBLISH 原样到达对端）
    #[tokio::test]
    async fn e2e_broker_to_client_passthrough() {
        let push = publish_pkt("sensors/t", 0, b"push");
        let (addr, _) = spawn_broker(vec![push.clone()]).await;
        let g = gw(&addr.to_string(), &[], &["sensors/#"]);
        let (mut w, mut r, h) = drive(g, ctx(7)).await;
        send_pkt(&mut w, &connect_pkt("c7")).await;
        let _ = read_packet(&mut r).await; // CONNACK
        let (b1, body) = read_packet(&mut r).await; // broker 主动 PUBLISH 透传
        let want = extract_packet(&mut push.clone()).ok().flatten().unwrap();
        assert_eq!((b1, body), want);
        close(w, h).await;
    }

    /// DISCONNECT 后会话正常结束（Ok 返回）
    #[tokio::test]
    async fn e2e_disconnect_ends_session() {
        let (addr, _) = spawn_broker(vec![]).await;
        let g = gw(&addr.to_string(), &["s/#"], &[]);
        let (mut w, _r, h) = drive(g, ctx(8)).await;
        send_pkt(&mut w, &connect_pkt("c8")).await;
        send_pkt(&mut w, &disconnect_pkt()).await;
        h.await.unwrap().unwrap();
    }
}
