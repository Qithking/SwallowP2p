//! HttpGw —— HTTP 反向代理网关（PF v1.2 §6.8 / FR-CONV-08，协议名 /peercap/httpapi/1.0.0）
//!
//! 语义：对端以"方法 + 路径"调用本机（或本机可达）HTTP 服务，基座做代理与出站目标收敛。
//! 线上契约（META + DATA 帧承载，续用 EOM 标志）：
//! 请求 = META 帧 JSON `HttpApiRequest{method,path,headers,body_len}` + body DATA 帧序列（末帧 EOM）；
//! 响应 = META 帧 JSON `HttpApiResponse{status,headers,body_len,truncated,error}` + body DATA 帧序列。
//!
//! 错误路径：信封非法/乱序 → NET-003 协议违规（断连）；ACL 未命中 → error 信封 "HTTP-002 ..."（会话
//! 继续）；SSRF/解析漂移 → "HTTP-003 ..."；上游失败/超时 → 502；请求体超限 → 413。
//!
//! 出站目标收敛三件套（PF 6.8）：① base 黑名单签发期校验（169.254.0.0/16、fe80::/10、0.0.0.0/::，
//! 解析后 IP 同样过黑名单）；② 域名首解析锁定 IP 集，每次转发前解析结果必须仍 ⊆ 锁定集（HTTP-003）；
//! ③ 3xx 一律不跟随（hyper 客户端默认行为），原样返回对端。

use std::collections::{BTreeMap, HashSet};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::header::{HeaderName, HeaderValue};
use hyper::Request;
use hyper_util::client::legacy::{connect::HttpConnector, Client};
use hyper_util::rt::TokioExecutor;
use serde::{Deserialize, Serialize};

use crate::converter::{Converter, Limits, RawStream, SessionCtx, SessionIo};
use crate::converters::{RateWindow, SessionGuard};
use crate::error::FabricError;
use crate::frame::{Frame, FrameCodec, FrameKind};
use futures::{SinkExt, StreamExt};
use tokio::io::{ReadHalf, WriteHalf};
use tokio_util::codec::{FramedRead, FramedWrite};

/// HttpGw 配置（PF 6.8：上层/部署方注入；base 是部署参数故不进 Registry::builtin()）
#[derive(Debug, Clone)]
pub struct HttpGwConfig {
    /// 上游 base URL：仅 http://，可带路径前缀（如 http://127.0.0.1:8080/api）
    pub base: String,
    /// 路径模板白名单（PF 6.8：`*` 仅单段且仅末段；`**` 一律拒绝；精确段大小写敏感；未命中默认拒绝）
    pub path_templates: Vec<String>,
    /// 响应体截断上限（默认 8 MiB）
    pub max_resp_bytes: usize,
    /// 请求体上限（超限回 413；默认 8 MiB）
    pub max_req_bytes: usize,
    /// 上游超时（默认 30s：连接/响应阶段整体超时 + body 逐帧停滞超时）
    pub upstream_timeout: Duration,
    /// RPM 滑窗限速（0 = 不限）
    pub rpm: u32,
    /// 滑窗时长（默认 60s；测试可调小）
    pub rate_window: Duration,
    /// 固定受控头名（默认 X-Peercap-Jti，值 = 会话 ID，用于追踪）
    pub controlled_header: String,
    /// 会话限额（并发上限承载 HTTP-001；其余沿用基座默认）
    pub limits: Limits,
}

impl Default for HttpGwConfig {
    fn default() -> Self {
        Self {
            base: String::new(),
            path_templates: Vec::new(),
            max_resp_bytes: 8 * 1024 * 1024,
            max_req_bytes: 8 * 1024 * 1024,
            upstream_timeout: Duration::from_secs(30),
            rpm: 0,
            rate_window: Duration::from_secs(60),
            controlled_header: "X-Peercap-Jti".into(),
            limits: Limits::default(),
        }
    }
}

/// DNS 解析抽象（可注入假解析器测试漂移；默认 TokioResolver）
#[async_trait]
pub trait DnsResolver: Send + Sync {
    async fn resolve(&self, host: &str) -> Result<Vec<IpAddr>, String>;
}

/// 默认解析器：IP 字面量直返（不查 DNS）；域名走 tokio lookup_host
pub struct TokioResolver;

#[async_trait]
impl DnsResolver for TokioResolver {
    async fn resolve(&self, host: &str) -> Result<Vec<IpAddr>, String> {
        if let Ok(ip) = host.parse::<IpAddr>() {
            return Ok(vec![ip]);
        }
        match tokio::net::lookup_host((host, 0u16)).await {
            Ok(it) => Ok(it.map(|a| a.ip()).collect()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// 黑名单（PF 6.8 三件套①：169.254.0.0/16、fe80::/10、0.0.0.0/::；环回与内网保留显式授权）
fn ip_forbidden(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_unspecified() || (v4.octets()[0] == 169 && v4.octets()[1] == 254),
        IpAddr::V6(v6) => v6.is_unspecified() || (v6.segments()[0] & 0xffc0) == 0xfe80,
    }
}

/// 路径模板段（编译期产物）
#[derive(Debug, Clone, PartialEq)]
enum Seg {
    Exact(String),
    Star,
}

/// 编译路径模板：按段分词；`*` 仅单段且仅末段；`**` 一律拒绝（PF 6.8）
fn compile_template(t: &str) -> Result<Vec<Seg>, FabricError> {
    let segs: Vec<&str> = t.trim_matches('/').split('/').collect();
    if segs.contains(&"**") {
        return Err(FabricError::Config(format!("HTTP 模板含 '**'（一律拒绝）: {t}")));
    }
    let star_pos = segs.iter().position(|s| *s == "*");
    if let Some(p) = star_pos {
        if p != segs.len() - 1 {
            return Err(FabricError::Config(format!(
                "HTTP 模板 '*' 仅允许出现在末段: {t}"
            )));
        }
    }
    Ok(segs
        .into_iter()
        .map(|s| if s == "*" { Seg::Star } else { Seg::Exact(s.to_string()) })
        .collect())
}

/// ACL 匹配：模板段数须与路径段数一致（`*` 单段）；精确段大小写敏感
fn template_matches(templates: &[Vec<Seg>], path: &str) -> bool {
    // query 部分不参与 ACL，但转发保留
    let p = path.split('?').next().unwrap_or(path);
    let segs: Vec<&str> = p.trim_matches('/').split('/').collect();
    templates.iter().any(|tpl| {
        tpl.len() == segs.len()
            && tpl.iter().zip(segs.iter()).all(|(t, s)| match t {
                Seg::Star => true,
                Seg::Exact(e) => e == s,
            })
    })
}

/// 请求信封（对端 → 本机，META 承载）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HttpApiRequest {
    pub method: String,
    pub path: String,
    /// 请求头（Host/Cookie/Authorization 由网关剥离；受控头由网关附加）
    pub headers: BTreeMap<String, String>,
    pub body_len: usize,
}

/// 响应信封（本机 → 对端，META 承载）；error 有值时 status/body 为错误语义载荷
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HttpApiResponse {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body_len: usize,
    pub truncated: bool,
    pub error: Option<String>,
}

impl HttpApiResponse {
    fn err(status: u16, seg: impl Into<String>) -> Self {
        Self {
            status,
            headers: BTreeMap::new(),
            body_len: 0,
            truncated: false,
            error: Some(seg.into()),
        }
    }
}

/// HttpGw 转换器（部署方经 HttpGw::new(cfg) 构造后显式注册）
pub struct HttpGw {
    cfg: HttpGwConfig,
    host: String,
    port: u16,
    prefix: String,
    templates: Vec<Vec<Seg>>,
    locked: Mutex<Option<HashSet<IpAddr>>>,
    window: tokio::sync::Mutex<RateWindow>,
    client: Client<HttpConnector, Full<Bytes>>,
    resolver: Arc<dyn DnsResolver>,
    active: Arc<std::sync::atomic::AtomicUsize>,
}

// legacy Client 内部句柄可跨线程共享（Send+Sync）
impl HttpGw {
    /// 构造 + 签发期校验（PF 6.8 三件套①：base 黑名单段在此拒绝，缺省即拒绝非法配置）
    pub fn new(cfg: HttpGwConfig) -> Result<Self, FabricError> {
        Self::with_resolver(cfg, Arc::new(TokioResolver))
    }

    pub fn with_resolver(
        cfg: HttpGwConfig,
        resolver: Arc<dyn DnsResolver>,
    ) -> Result<Self, FabricError> {
        let (host, port, prefix) = parse_base(&cfg.base)?;
        // 黑名单签发期校验：IP 字面量直接核对（域名字面无从核对，落解析后核对）
        if let Ok(ip) = host.parse::<IpAddr>() {
            if ip_forbidden(ip) {
                return Err(FabricError::Config(format!(
                    "HTTP-003 base 指向黑名单段（SSRF 防护）: {ip}"
                )));
            }
        }
        let mut templates = Vec::with_capacity(cfg.path_templates.len());
        for t in &cfg.path_templates {
            templates.push(compile_template(t)?);
        }
        let client = Client::builder(TokioExecutor::new()).build_http();
        Ok(Self {
            window: tokio::sync::Mutex::new(RateWindow::new(cfg.rpm, cfg.rate_window)),
            cfg,
            host,
            port,
            prefix,
            templates,
            locked: Mutex::new(None),
            client,
            resolver,
            active: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        })
    }

    /// 转发前 DNS 核对（三件套②）：首解析锁定 IP 集；此后解析结果必须 ⊆ 锁定集；
    /// 黑名单 IP（含解析后漂入的）一律 HTTP-003。返回本次核验通过的连接目标 IP。
    async fn check_target(&self) -> Result<IpAddr, String> {
        let ips = self.resolver.resolve(&self.host).await.map_err(|e| {
            format!("HTTP-003 出站目标解析失败 {host}: {e}", host = self.host)
        })?;
        if ips.is_empty() {
            return Err(format!("HTTP-003 出站目标解析为空: {}", self.host));
        }
        if let Some(bad) = ips.iter().find(|ip| ip_forbidden(**ip)) {
            return Err(format!("HTTP-003 出站目标命中黑名单段（SSRF 防护）: {bad}"));
        }
        let mut locked = self.locked.lock().expect("poisoned");
        match locked.as_ref() {
            None => {
                let set: HashSet<IpAddr> = ips.iter().copied().collect();
                let ip = ips[0];
                *locked = Some(set);
                Ok(ip)
            }
            Some(set) => {
                if ips.iter().all(|ip| set.contains(ip)) {
                    Ok(ips[0])
                } else {
                    Err(format!(
                        "HTTP-003 出站目标解析漂移: {ips:?} 不在锁定集内（防 DNS rebinding）"
                    ))
                }
            }
        }
    }

    /// 向上游转发一次请求，返回响应信封（不含 body 字节）。
    /// 连接目标使用锁定 IP（三件套②真正收敛出站）；Host 头保留原 host，语义不变。
    async fn forward(
        &self,
        req: HttpApiRequest,
        body: Vec<u8>,
        session_id: u64,
        target_ip: IpAddr,
    ) -> (HttpApiResponse, Vec<u8>) {
        let uri = format!(
            "http://{ip}:{port}{prefix}{path}",
            ip = target_ip,
            port = self.port,
            prefix = self.prefix,
            path = req.path,
        );
        let method = match hyper::Method::from_bytes(req.method.as_bytes()) {
            Ok(m) => m,
            Err(_) => {
                return (
                    HttpApiResponse::err(400, "HTTP-001 method 非法"),
                    Vec::new(),
                )
            }
        };
        let mut builder = Request::builder().method(method).uri(uri);
        // 头剥离（PF 6.8）：Cookie/Authorization/Host 不透传（大小写不敏感）
        const STRIP: [&str; 3] = ["cookie", "authorization", "host"];
        for (k, v) in &req.headers {
            if STRIP.iter().any(|s| k.eq_ignore_ascii_case(s)) {
                continue;
            }
            if let (Ok(name), Ok(val)) = (
                HeaderName::from_bytes(k.as_bytes()),
                HeaderValue::from_str(v),
            ) {
                builder = builder.header(name, val);
            }
        }
        // Host 头：URI 用锁定 IP 直连，Host 保留 base 原 host（域名时上游虚拟主机语义不变）
        let host_hdr = if self.port == 80 {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.port)
        };
        if let Ok(val) = HeaderValue::from_str(&host_hdr) {
            builder = builder.header("host", val);
        }
        // 附加固定受控头（值 = 会话 ID）
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(self.cfg.controlled_header.as_bytes()),
            HeaderValue::from_str(&session_id.to_string()),
        ) {
            builder = builder.header(name, val);
        }
        let Ok(hreq) = builder.body(Full::new(Bytes::from(body))) else {
            return (HttpApiResponse::err(500, "HTTP-001 请求构造失败"), Vec::new());
        };
        // 上游超时（连接 + 响应头阶段整体超时）
        let resp = match tokio::time::timeout(self.cfg.upstream_timeout, self.client.request(hreq))
            .await
        {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                return (
                    HttpApiResponse::err(502, format!("HTTP-001 上游失败: {e}")),
                    Vec::new(),
                )
            }
            Err(_) => {
                return (
                    HttpApiResponse::err(504, "HTTP-001 上游超时"),
                    Vec::new(),
                )
            }
        };
        let (parts, body) = resp.into_parts();
        let mut headers = BTreeMap::new();
        for (k, v) in &parts.headers {
            if let Ok(vs) = v.to_str() {
                headers
                    .entry(k.as_str().to_string())
                    .and_modify(|cur: &mut String| {
                        cur.push(',');
                        cur.push_str(vs);
                    })
                    .or_insert_with(|| vs.to_string());
            }
        }
        // 3xx 不跟随：hyper 客户端默认不跟随，状态原样透传（三件套③）
        // body 收集：逐帧停滞超时 + 超 max_resp_bytes 截断
        let mut buf: Vec<u8> = Vec::new();
        let mut truncated = false;
        let mut body = body;
        // 逐帧收集；结束 / 错误 / 停滞超时退出循环：以已收字节回给对端
        while let Ok(Some(Ok(frame))) = tokio::time::timeout(self.cfg.upstream_timeout, body.frame()).await {
            if let Some(data) = frame.data_ref() {
                let over = buf.len() + data.len() > self.cfg.max_resp_bytes;
                if over {
                    let take = self.cfg.max_resp_bytes - buf.len();
                    buf.extend_from_slice(&data[..take]);
                    truncated = true;
                    break;
                }
                buf.extend_from_slice(data);
            }
        }
        (
            HttpApiResponse {
                status: parts.status.as_u16(),
                headers,
                body_len: buf.len(),
                truncated,
                error: None,
            },
            buf,
        )
    }
}

/// 解析 base URL（手写：仅 http://；host[:port][/prefix]；IPv6 方括号支持）
fn parse_base(base: &str) -> Result<(String, u16, String), FabricError> {
    let rest = base
        .strip_prefix("http://")
        .ok_or_else(|| FabricError::Config(format!("HTTP base 仅支持 http://: {base}")))?;
    let (authority, prefix) = match rest.find('/') {
        Some(i) => (&rest[..i], rest[i..].to_string()),
        None => (rest, "/".to_string()),
    };
    if authority.is_empty() {
        return Err(FabricError::Config(format!("HTTP base 缺 host: {base}")));
    }
    let (host, port) = if let Some(stripped) = authority.strip_prefix('[') {
        // IPv6 [::1]:8080
        let end = stripped
            .find(']')
            .ok_or_else(|| FabricError::Config(format!("HTTP base IPv6 括号不闭合: {base}")))?;
        let h = stripped[..end].to_string();
        let port = stripped[end + 1..]
            .strip_prefix(':')
            .map(|p| p.parse::<u16>().map_err(|_| FabricError::Config("HTTP base 端口非法".into())))
            .transpose()?
            .unwrap_or(80);
        (h, port)
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) => (
                h.to_string(),
                p.parse::<u16>()
                    .map_err(|_| FabricError::Config(format!("HTTP base 端口非法: {base}")))?,
            ),
            None => (authority.to_string(), 80),
        }
    };
    Ok((host, port, prefix))
}

/// 读一帧（空闲超时结束会话）；CLOSE → None；解码错误 → 协议违规
async fn read_frame(
    reader: &mut FramedRead<ReadHalf<RawStream>, FrameCodec>,
    idle: Duration,
) -> Result<Option<Frame>, FabricError> {
    match tokio::time::timeout(idle, reader.next()).await {
        Err(_) => Ok(None), // 空闲超时：会话自然结束
        Ok(None) => Ok(None),
        Ok(Some(Err(e))) => Err(FabricError::ProtocolViolation(format!("NET-003 帧解码失败: {e}"))),
        Ok(Some(Ok(f))) => Ok(Some(f)),
    }
}

/// 读取请求体：DATA 帧序列累计 body_len 字节（提前 EOM / 超量均计违规）。
/// 缓冲硬上限 max：超出部分不进缓冲（丢弃）但继续收完声明长度，保持帧流同步，
/// 供调用方按信封声明回 413（防恶意超大 body_len 无上限累积内存）。
async fn read_body(
    reader: &mut FramedRead<ReadHalf<RawStream>, FrameCodec>,
    body_len: usize,
    max: usize,
    idle: Duration,
) -> Result<Vec<u8>, FabricError> {
    let mut body = Vec::with_capacity(body_len.min(max).min(64 * 1024));
    let mut total: usize = 0; // 实收字节总数（含被上限钳制丢弃的部分）
    while total < body_len {
        let Some(f) = read_frame(reader, idle).await? else {
            return Err(FabricError::ProtocolViolation(
                "NET-003 body 未收完对端即关闭".into(),
            ));
        };
        match f.kind {
            FrameKind::Data => {
                total += f.payload.len();
                if total > body_len {
                    return Err(FabricError::ProtocolViolation(
                        "NET-003 请求体超信封 body_len".into(),
                    ));
                }
                // 缓冲硬上限：超出 max 的载荷不进缓冲（丢弃），流继续收完保持同步
                let room = max.saturating_sub(body.len());
                body.extend_from_slice(&f.payload[..f.payload.len().min(room)]);
                if f.is_eom() && total < body_len {
                    return Err(FabricError::ProtocolViolation(
                        "NET-003 提前 EOM（body 不完整）".into(),
                    ));
                }
            }
            FrameKind::Close => {
                return Err(FabricError::ProtocolViolation(
                    "NET-003 body 未收完收到 CLOSE".into(),
                ))
            }
            _ => {
                return Err(FabricError::ProtocolViolation(
                    "NET-003 body 期间出现非 DATA 帧".into(),
                ))
            }
        }
    }
    Ok(body)
}

/// 发送响应信封 + body（DATA 帧分块 ≤1 MiB，末帧 EOM）
async fn write_response(
    writer: &mut FramedWrite<WriteHalf<RawStream>, FrameCodec>,
    resp: &HttpApiResponse,
    body: &[u8],
) -> Result<(), FabricError> {
    let meta = serde_json::to_vec(resp)
        .map_err(|e| FabricError::Config(format!("响应信封序列化失败: {e}")))?;
    writer
        .send(Frame::new(FrameKind::Meta, 0, meta)?)
        .await
        .map_err(|e| FabricError::Io(std::io::Error::other(e.to_string())))?;
    for (i, chunk) in body.chunks(crate::frame::MAX_PAYLOAD_BYTES).enumerate() {
        let last = i == body.chunks(crate::frame::MAX_PAYLOAD_BYTES).count() - 1;
        let flags = if last { crate::frame::FLAG_EOM } else { 0 };
        writer
            .send(Frame::new(FrameKind::Data, flags, chunk.to_vec())?)
            .await
            .map_err(|e| FabricError::Io(std::io::Error::other(e.to_string())))?;
    }
    writer
        .flush()
        .await
        .map_err(|e| FabricError::Io(std::io::Error::other(e.to_string())))?;
    Ok(())
}

#[async_trait]
impl Converter for HttpGw {
    fn proto(&self) -> &str {
        "/peercap/httpapi/1.0.0"
    }

    fn describe(&self) -> String {
        format!(
            "HttpGw base={} 模板={:?} rpm={} max_resp={}B",
            self.cfg.base, self.cfg.path_templates, self.cfg.rpm, self.cfg.max_resp_bytes
        )
    }

    async fn open(&self, ctx: SessionCtx, mut io: SessionIo) -> Result<(), FabricError> {
        // 并发会话上限（HTTP-001）
        let _guard = SessionGuard::acquire(&self.active, self.cfg.limits.max_sessions, "HTTP")?;
        let idle = ctx.limits.idle_timeout;
        loop {
            // 读请求 META 信封
            let frame = match read_frame(&mut io.reader, idle).await? {
                None => return Ok(()), // 对端关闭 / 空闲超时：会话结束
                Some(f) => f,
            };
            match frame.kind {
                FrameKind::Close => return Ok(()),
                FrameKind::Meta => {}
                _ => {
                    return Err(FabricError::ProtocolViolation(
                        "NET-003 请求须以 META 信封开始".into(),
                    ))
                }
            }
            let Ok(req) = serde_json::from_slice::<HttpApiRequest>(&frame.payload) else {
                return Err(FabricError::ProtocolViolation(
                    "NET-003 HTTP 请求信封非法".into(),
                ));
            };
            // 读请求体（缓冲硬上限 = max_req_bytes：超出部分丢弃但收完流，保持帧同步）
            let body = match read_body(&mut io.reader, req.body_len, self.cfg.max_req_bytes, idle)
                .await
            {
                Ok(b) => b,
                Err(e) => return Err(e),
            };
            // 请求体超限（按信封声明判定，缓冲已被钳制）→ 413（会话继续）
            if req.body_len > self.cfg.max_req_bytes {
                let r = HttpApiResponse::err(413, "HTTP-001 请求体超限");
                write_response(&mut io.writer, &r, &[]).await?;
                continue;
            }
            // ACL：路径模板未命中 → HTTP-002（默认拒绝，会话继续）
            if !template_matches(&self.templates, &req.path) {
                let r = HttpApiResponse::err(403, format!("HTTP-002 路径不在 ACL 内: {}", req.path));
                write_response(&mut io.writer, &r, &[]).await?;
                continue;
            }
            // RPM 滑窗限速（0 = 不限）
            if self.cfg.rpm > 0 {
                self.window.lock().await.acquire().await;
            }
            // 出站目标收敛（三件套②）：解析锁定 + 漂移拒绝
            let target_ip = match self.check_target().await {
                Ok(ips) => ips,
                Err(msg) => {
                    let r = HttpApiResponse::err(502, msg);
                    write_response(&mut io.writer, &r, &[]).await?;
                    continue;
                }
            };
            // 转发上游并回响应（上游失败/超时 → 502/504 错误信封，会话继续）
            let (resp, rbody) = self.forward(req, body, ctx.session_id, target_ip).await;
            write_response(&mut io.writer, &resp, &rbody).await?;
        }
    }

    fn abort(&self, _session_id: &str) {
        // 无长持资源；会话由帧循环自管（上游请求随会话帧通道终止）
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::converter::SessionStats;
    use crate::peer::PeerId;
    use std::time::Instant;

    fn ctx(session_id: u64) -> SessionCtx {
        SessionCtx {
            session_id,
            peer: PeerId::new("12D3KooWPeer"),
            proto: "/peercap/httpapi/1.0.0".into(),
            params: String::new(),
            limits: Limits::default(),
            stats: Arc::new(SessionStats::default()),
            on_violation: None,
        }
    }

    fn gw(base: &str, templates: &[&str], cfg_tweak: impl FnOnce(&mut HttpGwConfig)) -> HttpGw {
        let mut cfg = HttpGwConfig {
            base: base.into(),
            path_templates: templates.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        };
        cfg_tweak(&mut cfg);
        HttpGw::new(cfg).unwrap()
    }

    /// 假解析器：按调用次序弹出预设答案（仅剩一个时固定复用，可模拟 DNS 漂移）
    struct FakeResolver(std::sync::Mutex<Vec<Vec<IpAddr>>>);

    #[async_trait]
    impl DnsResolver for FakeResolver {
        async fn resolve(&self, _host: &str) -> Result<Vec<IpAddr>, String> {
            let mut q = self.0.lock().unwrap();
            if q.len() > 1 {
                Ok(q.remove(0))
            } else {
                Ok(q.first().cloned().unwrap_or_default())
            }
        }
    }

    fn v4(a: u8, b: u8, c: u8, d: u8) -> IpAddr {
        format!("{a}.{b}.{c}.{d}").parse().unwrap()
    }

    // ---------- 纯函数：路径模板（PF 6.8） ----------

    #[test]
    fn template_exact_match() {
        let t = compile_template("/api/users").unwrap();
        assert!(template_matches(std::slice::from_ref(&t), "/api/users"));
        assert!(!template_matches(std::slice::from_ref(&t), "/api/users/1"));
        assert!(!template_matches(std::slice::from_ref(&t), "/api"));
    }

    #[test]
    fn template_star_end_segment_only() {
        let t = compile_template("/api/*").unwrap();
        assert!(template_matches(std::slice::from_ref(&t), "/api/users"));
        assert!(!template_matches(std::slice::from_ref(&t), "/api/users/1"));
        assert!(!template_matches(std::slice::from_ref(&t), "/api"));
        // '*' 非末段 → 编译拒绝
        assert!(compile_template("/api/*/detail").is_err());
        // '**' 一律拒绝
        assert!(compile_template("/api/**").is_err());
    }

    #[test]
    fn template_case_sensitive_and_query_split() {
        let t = compile_template("/api/users").unwrap();
        assert!(!template_matches(std::slice::from_ref(&t), "/API/users"));
        // query 不参与 ACL（转发原样保留）
        assert!(template_matches(std::slice::from_ref(&t), "/api/users?x=1"));
    }

    #[test]
    fn template_default_deny() {
        // 无模板 → 全拒
        assert!(!template_matches(&[], "/anything"));
    }

    // ---------- 纯函数：base 解析与签发期黑名单 ----------

    #[test]
    fn base_parse_scheme_prefix_port() {
        assert_eq!(parse_base("http://127.0.0.1:8080/api").unwrap(), ("127.0.0.1".into(), 8080, "/api".into()));
        assert_eq!(parse_base("http://example.com").unwrap(), ("example.com".into(), 80, "/".into()));
        assert_eq!(parse_base("http://[::1]:9090/x").unwrap(), ("::1".into(), 9090, "/x".into()));
        // 非 http scheme 拒绝（HTTPS 不支持——上游由网关本机出站）
        assert!(parse_base("https://example.com").is_err());
        assert!(parse_base("ftp://x").is_err());
        assert!(parse_base("http://").is_err());
    }

    #[test]
    fn base_blacklist_rejects_at_issuance() {
        // PF 6.8 三件套①：169.254.0.0/16、fe80::/10、0.0.0.0/:: 签发期拒绝
        for bad in ["http://169.254.169.254/latest/meta-data", "http://0.0.0.0:80", "http://[::]:8080"] {
            let cfg = HttpGwConfig { base: bad.into(), ..Default::default() };
            assert!(HttpGw::new(cfg).is_err(), "{bad} 应被签发期拒绝");
        }
        // 环回与内网保留显式授权（不影响本机服务用例）
        for ok in ["http://127.0.0.1:8080", "http://10.0.0.5:80"] {
            let cfg = HttpGwConfig { base: ok.into(), ..Default::default() };
            assert!(HttpGw::new(cfg).is_ok(), "{ok} 应允许显式授权");
        }
        // fe80:: 链路本地（方括号 IPv6）
        let cfg = HttpGwConfig { base: "http://[fe80::1]:8080".into(), ..Default::default() };
        assert!(HttpGw::new(cfg).is_err());
    }

    // ---------- RateWindow 滑窗限速 ----------

    #[tokio::test]
    async fn rate_window_slides() {
        let mut w = RateWindow::new(1, Duration::from_millis(150));
        w.acquire().await; // 第 1 个立即放行
        let t0 = Instant::now();
        w.acquire().await; // 第 2 个须等最早事件滑出窗口
        assert!(t0.elapsed() >= Duration::from_millis(140), "实际等待 {:?}", t0.elapsed());
    }

    // ---------- 端到端：mini HTTP 上游（hyper http1 server）+ 统一帧驱动 ----------

    use hyper::body::Incoming;
    use hyper::{Request, Response};
    use hyper_util::rt::TokioIo;
    use std::convert::Infallible;
    use std::net::SocketAddr;

    /// 上游收到的请求记录（供剥离/受控头断言）
    struct UpReq {
        method: String,
        uri: String,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    }

    type UpResp = (u16, Vec<(String, String)>, Vec<u8>);

    /// mini 上游：127.0.0.1 随机端口；按队列弹出预设响应（空则回 200）
    async fn spawn_upstream(
        responses: Vec<UpResp>,
    ) -> (SocketAddr, Arc<std::sync::Mutex<Vec<UpReq>>>) {
        use hyper::server::conn::http1;
        use hyper::service::service_fn;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let queue = Arc::new(std::sync::Mutex::new(std::collections::VecDeque::from(responses)));
        let records: Arc<std::sync::Mutex<Vec<UpReq>>> = Arc::default();
        let rec_inner = records.clone();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else { return };
                let io = TokioIo::new(stream);
                let queue = queue.clone();
                let recs = rec_inner.clone();
                tokio::spawn(async move {
                    let svc = service_fn(move |req: Request<Incoming>| {
                        let queue = queue.clone();
                        let recs = recs.clone();
                        async move {
                            let (parts, body) = req.into_parts();
                            let body =
                                BodyExt::collect(body).await.unwrap().to_bytes().to_vec();
                            let headers = parts
                                .headers
                                .iter()
                                .map(|(k, v)| {
                                    (k.as_str().to_string(), v.to_str().unwrap_or("").to_string())
                                })
                                .collect();
                            recs.lock().unwrap().push(UpReq {
                                method: parts.method.as_str().to_string(),
                                uri: parts.uri.to_string(),
                                headers,
                                body,
                            });
                            let (status, hdrs, rb) = queue.lock().unwrap().pop_front().unwrap_or((200, vec![], vec![]));
                            let mut b = Response::builder().status(status);
                            for (k, v) in hdrs {
                                b = b.header(k, v);
                            }
                            Ok::<_, Infallible>(b.body(Full::new(Bytes::from(rb))).unwrap())
                        }
                    });
                    let _ = http1::Builder::new().serve_connection(io, svc).await;
                });
            }
        });
        (addr, records)
    }

    type TestW = FramedWrite<WriteHalf<tokio::io::DuplexStream>, FrameCodec>;
    type TestR = FramedRead<ReadHalf<tokio::io::DuplexStream>, FrameCodec>;

    /// 启动一次会话：duplex 模拟对端子流，converter 后台运行
    async fn drive(g: HttpGw, sid: u64) -> (TestW, TestR, tokio::task::JoinHandle<Result<(), FabricError>>) {
        let (a, b) = tokio::io::duplex(64 * 1024);
        let io = SessionIo::new(Box::new(b));
        let handle = tokio::spawn(async move { g.open(ctx(sid), io).await });
        let (ar, aw) = tokio::io::split(a);
        (FramedWrite::new(aw, FrameCodec), FramedRead::new(ar, FrameCodec), handle)
    }

    /// 客户端发请求信封 + body（DATA EOM）
    async fn send_request(w: &mut TestW, method: &str, path: &str, body: &[u8], extra: &[(&str, &str)]) {
        let mut headers = BTreeMap::new();
        for (k, v) in extra {
            headers.insert(k.to_string(), v.to_string());
        }
        let env = HttpApiRequest {
            method: method.into(),
            path: path.into(),
            headers,
            body_len: body.len(),
        };
        w.send(Frame::new(FrameKind::Meta, 0, serde_json::to_vec(&env).unwrap()).unwrap()).await.unwrap();
        if !body.is_empty() {
            w.send(Frame::new(FrameKind::Data, crate::frame::FLAG_EOM, body.to_vec()).unwrap()).await.unwrap();
        }
    }

    /// 客户端读响应信封 + body
    async fn read_response(r: &mut TestR) -> (HttpApiResponse, Vec<u8>) {
        let mut resp = None;
        for _ in 0..5 {
            let f = r.next().await.unwrap().unwrap();
            if f.kind == FrameKind::Meta {
                resp = Some(serde_json::from_slice::<HttpApiResponse>(&f.payload).unwrap());
                break;
            }
        }
        let resp = resp.expect("no meta response");
        let mut body = Vec::new();
        while body.len() < resp.body_len {
            let f = r.next().await.unwrap().unwrap();
            assert_eq!(f.kind, FrameKind::Data);
            body.extend_from_slice(&f.payload);
        }
        (resp, body)
    }

    async fn close_session(mut w: TestW, handle: tokio::task::JoinHandle<Result<(), FabricError>>) {
        w.send(Frame::close("test done").unwrap()).await.unwrap();
        drop(w); // 释放 writer 半边，网关读到 EOF
        handle.await.unwrap().unwrap();
    }

    fn up_header<'a>(rec: &'a UpReq, name: &str) -> Option<&'a str> {
        rec.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    #[tokio::test]
    async fn e2e_forward_strips_headers_and_adds_controlled() {
        let (addr, recs) = spawn_upstream(vec![(
            200,
            vec![("content-type".into(), "application/json".into())],
            br#"{"ok":true}"#.to_vec(),
        )])
        .await;
        let g = gw(&format!("http://{addr}/api"), &["/*"], |_| {});
        let (mut w, mut r, handle) = drive(g, 42).await;
        send_request(&mut w, "POST", "/users?x=1", b"hello-upstream", &[
            ("Cookie", "sid=xyz"),
            ("Authorization", "Bearer t"),
            ("Host", "evil.example"),
            ("X-Custom", "keepme"),
        ])
        .await;
        let (resp, body) = read_response(&mut r).await;
        assert_eq!(resp.status, 200);
        assert_eq!(resp.error, None);
        assert_eq!(body, br#"{"ok":true}"#);
        let rec = recs.lock().unwrap().pop().unwrap();
        assert_eq!(rec.method, "POST");
        assert_eq!(rec.uri, "/api/users?x=1", "prefix + path 原样拼接");
        assert!(up_header(&rec, "cookie").is_none(), "Cookie 须剥离");
        assert!(up_header(&rec, "authorization").is_none(), "Authorization 须剥离");
        assert_eq!(up_header(&rec, "host"), Some(addr.to_string().as_str()), "Host 保留 base");
        assert!(up_header(&rec, "x-custom").is_some(), "自定义头透传");
        assert_eq!(up_header(&rec, "x-peercap-jti"), Some("42"), "受控头=会话ID");
        assert_eq!(rec.body, b"hello-upstream");
        close_session(w, handle).await;
    }

    #[tokio::test]
    async fn e2e_3xx_passthrough_never_followed() {
        // AC-M3-02 之一：3xx 一律不跟随，原样透传给对端
        let (addr, recs) = spawn_upstream(vec![(
            302,
            vec![("location".into(), "http://169.254.169.254/latest".into())],
            vec![],
        )])
        .await;
        let g = gw(&format!("http://{addr}"), &["/*"], |_| {});
        let (mut w, mut r, handle) = drive(g, 7).await;
        send_request(&mut w, "GET", "/redir", b"", &[]).await;
        let (resp, body) = read_response(&mut r).await;
        assert_eq!(resp.status, 302);
        assert_eq!(up_header_of(&resp, "location").as_deref(), Some("http://169.254.169.254/latest"));
        assert!(body.is_empty());
        assert_eq!(recs.lock().unwrap().len(), 1, "不跟随：仅一次上游请求");
        close_session(w, handle).await;
    }

    fn up_header_of(resp: &HttpApiResponse, name: &str) -> Option<String> {
        resp.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone())
    }

    #[tokio::test]
    async fn e2e_resp_truncation_marks_flag() {
        let big = vec![b'x'; 1000];
        let (addr, _) = spawn_upstream(vec![(200, vec![], big)]).await;
        let g = gw(&format!("http://{addr}"), &["/*"], |c| c.max_resp_bytes = 100);
        let (mut w, mut r, handle) = drive(g, 8).await;
        send_request(&mut w, "GET", "/big", b"", &[]).await;
        let (resp, body) = read_response(&mut r).await;
        assert_eq!(resp.status, 200);
        assert!(resp.truncated, "截断标志置位");
        assert_eq!(resp.body_len, 100);
        assert_eq!(body.len(), 100);
        close_session(w, handle).await;
    }

    #[tokio::test]
    async fn e2e_acl_miss_http002_then_session_continues() {
        let (addr, recs) = spawn_upstream(vec![(200, vec![], b"ok".to_vec())]).await;
        let g = gw(&format!("http://{addr}"), &["/api/*"], |_| {});
        let (mut w, mut r, handle) = drive(g, 9).await;
        send_request(&mut w, "GET", "/secret/x", b"", &[]).await;
        let (resp, body) = read_response(&mut r).await;
        assert_eq!(resp.status, 403);
        assert!(resp.error.unwrap().contains("HTTP-002"));
        assert!(body.is_empty());
        // ACL 拒绝不产生上游请求（默认拒绝内置）
        assert_eq!(recs.lock().unwrap().len(), 0);
        // 会话继续：合法请求仍可服务
        send_request(&mut w, "GET", "/api/data", b"", &[]).await;
        let (resp2, body2) = read_response(&mut r).await;
        assert_eq!(resp2.status, 200);
        assert_eq!(body2, b"ok");
        close_session(w, handle).await;
    }

    #[tokio::test]
    async fn e2e_dns_drift_rejected_http003() {
        // AC-M3-02 之二：首解析锁定后漂移即拒（防 DNS rebinding）
        let (addr, recs) = spawn_upstream(vec![(200, vec![], b"ok".to_vec())]).await;
        let cfg = HttpGwConfig {
            base: format!("http://upstream.test:{}", addr.port()),
            path_templates: vec!["/*".into()],
            ..Default::default()
        };
        let g = HttpGw::with_resolver(
            cfg,
            Arc::new(FakeResolver(std::sync::Mutex::new(vec![
                vec![v4(127, 0, 0, 1)], // 首解析：真实上游
                vec![v4(8, 8, 8, 8)],   // 漂移
            ]))),
        )
        .unwrap();
        let (mut w, mut r, handle) = drive(g, 5).await;
        send_request(&mut w, "GET", "/data", b"", &[]).await;
        let (resp1, _) = read_response(&mut r).await;
        assert_eq!(resp1.status, 200, "首解析锁定成功");
        send_request(&mut w, "GET", "/data", b"", &[]).await;
        let (resp2, _) = read_response(&mut r).await;
        assert_eq!(resp2.status, 502);
        assert!(resp2.error.unwrap().contains("HTTP-003"), "漂移拒绝");
        assert_eq!(recs.lock().unwrap().len(), 1, "漂移后不产生新上游请求");
        close_session(w, handle).await;
    }

    #[tokio::test]
    async fn e2e_req_body_over_limit_413() {
        let (addr, recs) = spawn_upstream(vec![]).await;
        let g = gw(&format!("http://{addr}"), &["/*"], |c| c.max_req_bytes = 10);
        let (mut w, mut r, handle) = drive(g, 3).await;
        send_request(&mut w, "POST", "/upload", &[0u8; 20], &[]).await;
        let (resp, body) = read_response(&mut r).await;
        assert_eq!(resp.status, 413);
        assert!(body.is_empty());
        assert_eq!(recs.lock().unwrap().len(), 0, "超限不转发");
        close_session(w, handle).await;
    }

    /// read_body 缓冲硬上限回归（评审③）：多帧累计超限（声明 body_len 4096 > 上限 1024，
    /// DATA 帧逐帧到达）→ 缓冲被钳制、按信封声明回 413，且会话继续、后续请求正常服务
    #[tokio::test]
    async fn e2e_req_body_multi_frame_over_limit_413_session_continues() {
        let (addr, recs) = spawn_upstream(vec![(200, vec![], b"ok".to_vec())]).await;
        let g = gw(&format!("http://{addr}"), &["/*"], |c| c.max_req_bytes = 1024);
        let (mut w, mut r, handle) = drive(g, 4).await;
        // META 声明 body_len=4096，分 4 帧 × 1 KiB 发送（末帧 EOM）
        let env = HttpApiRequest {
            method: "POST".into(),
            path: "/upload".into(),
            headers: BTreeMap::new(),
            body_len: 4096,
        };
        w.send(Frame::new(FrameKind::Meta, 0, serde_json::to_vec(&env).unwrap()).unwrap())
            .await
            .unwrap();
        for i in 0..4u8 {
            let last = i == 3;
            let flags = if last { crate::frame::FLAG_EOM } else { 0 };
            w.send(Frame::new(FrameKind::Data, flags, vec![i; 1024]).unwrap()).await.unwrap();
        }
        let (resp, body) = read_response(&mut r).await;
        assert_eq!(resp.status, 413, "累计超限应回 413");
        assert!(body.is_empty());
        assert_eq!(recs.lock().unwrap().len(), 0, "超限不转发");
        // 会话继续：合法请求仍可服务（/* 单段通配 → 用单段路径）
        send_request(&mut w, "GET", "/data", b"", &[]).await;
        let (resp2, body2) = read_response(&mut r).await;
        assert_eq!(resp2.status, 200);
        assert_eq!(body2, b"ok");
        close_session(w, handle).await;
    }

    #[tokio::test]
    async fn e2e_rpm_sliding_window_delays_third() {
        let (addr, _) = spawn_upstream(vec![
            (200, vec![], b"ok".to_vec()),
            (200, vec![], b"ok".to_vec()),
            (200, vec![], b"ok".to_vec()),
        ])
        .await;
        let g = gw(&format!("http://{addr}"), &["/*"], |c| {
            c.rpm = 2;
            c.rate_window = Duration::from_millis(400);
        });
        let (mut w, mut r, handle) = drive(g, 11).await;
        let t0 = Instant::now();
        send_request(&mut w, "GET", "/a", b"", &[]).await;
        let _ = read_response(&mut r).await;
        send_request(&mut w, "GET", "/b", b"", &[]).await;
        let _ = read_response(&mut r).await;
        // 窗口内已有 2 个事件：第 3 个须等窗口滑动
        send_request(&mut w, "GET", "/c", b"", &[]).await;
        let _ = read_response(&mut r).await;
        assert!(t0.elapsed() >= Duration::from_millis(380), "第 3 请求被限速延迟: {:?}", t0.elapsed());
        close_session(w, handle).await;
    }
}
