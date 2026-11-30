//! PrintGw —— 打印转换器（PF v1.5 §6.15，协议名 /peercap/print/1.0.0）
//!
//! 语义：对端可枚举本机打印机（Gate 可见集）并提交打印任务——本机打印机以授权名单形态给对端用。
//! request-response 信令（对齐 6.8 HttpGw：FrameCodec 帧承载 + JSON 信封、单任务 16 MiB、
//! 违规 3 次断连）；submit 的打印数据走 DATA 帧序列（末帧 EOM），响应纯 META 信封。
//!
//! 授权分层（对齐 HttpGw「Gate 裁决 open + 转换器内部 ACL 裁决每 op」）：
//! - open 信封 target = 打印机名单模式（与 allow.toml 条目 target 一致，如 "HP-*" 或 "*"），
//!   调度器经 Gate admit 裁决后以 ctx.params 原样传入；
//! - 会话内三动作以该模式过滤/裁决：list → backend 全量清单按模式过滤（Gate 可见集，防枚举
//!   探测）；submit → printer 名须匹配模式（PRINT-001）；status → job_id 限本会话提交的任务
//!   （跨会话不可见 = PRINT-001）。
//!
//! 错误段位（PF 6.15）：PRINT-001 打印机不可见/不存在 / PRINT-002 任务提交失败 /
//! PRINT-003 信封或参数违规（会话继续）；信封 JSON 非法/帧乱序 → NET-003 协议违规断连。
//! RPM 滑窗限速（governor，对齐 6.8 口径：窗口内超限等待至最早事件滑出后放行）。

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::converter::{Converter, Limits, SessionCtx, SessionIo};
use crate::converters::{read_body, read_frame, RateWindow, SessionGuard};
use crate::error::FabricError;
use crate::frame::{Frame, FrameKind};
use futures::SinkExt;
use tokio_util::codec::FramedRead;

/// 打印机条目（list 动作返回：名称 / 默认标记 / 状态摘要）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrinterInfo {
    pub name: String,
    pub is_default: bool,
    /// 状态摘要（如 ready / idle / offline；后端语义）
    pub status: String,
}

/// 任务状态（PF 6.15：queued / printing / done / failed）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobState {
    Queued,
    Printing,
    Done,
    Failed,
}

/// 请求信封（对端 → 本机，META 承载）；submit 的数据本体走 DATA 帧序列（末帧 EOM）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrintRequest {
    /// 动作：list | submit | status
    pub op: String,
    /// submit：目标打印机名
    #[serde(default)]
    pub printer: String,
    /// submit：任务标题（缺省 "fabric-print"）
    #[serde(default)]
    pub title: String,
    /// submit：数据 MIME（缺省 application/octet-stream）
    #[serde(default)]
    pub mime: String,
    /// submit：DATA 帧总长声明（对齐 HttpApiRequest.body_len 语义）
    #[serde(default)]
    pub data_len: usize,
    /// status：任务 id
    #[serde(default)]
    pub job_id: String,
}

impl PrintRequest {
    /// list 请求（枚举 Gate 可见打印机）
    pub fn list() -> Self {
        Self {
            op: "list".into(),
            printer: String::new(),
            title: String::new(),
            mime: String::new(),
            data_len: 0,
            job_id: String::new(),
        }
    }

    /// status 请求（查询本会话提交任务的状态）
    pub fn status(job_id: &str) -> Self {
        Self {
            op: "status".into(),
            printer: String::new(),
            title: String::new(),
            mime: String::new(),
            data_len: 0,
            job_id: job_id.into(),
        }
    }
}

/// 响应信封（本机 → 对端，META 承载）；error 有值时其余字段为错误语义（会话继续）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrintResponse {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub printers: Option<Vec<PrinterInfo>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<JobState>,
}

impl PrintResponse {
    fn err(seg: impl Into<String>) -> Self {
        Self { ok: false, error: Some(seg.into()), printers: None, job_id: None, state: None }
    }
}

/// 打印后端抽象（PF 6.15）：本机打印机枚举与任务提交；部署方注入（CupsBackend / 测试 mock）
#[async_trait]
pub trait PrintBackend: Send + Sync {
    async fn list(&self) -> Result<Vec<PrinterInfo>, String>;
    /// 提交打印任务：data 假脱机由后端承载，返回后端 job id
    async fn submit(
        &self,
        printer: &str,
        title: &str,
        mime: &str,
        data: &[u8],
    ) -> Result<String, String>;
    async fn status(&self, job_id: &str) -> Result<JobState, String>;
}

/// CUPS 打印后端（macOS/Linux）：`lpstat -p` 枚举 + `lp -d <printer> -t <title>` 提交 +
/// `lpstat` 队列/完成查询（子进程调用 + 超时控制，PF 6.15）。Windows 首版不含 PrintGw
/// （编译门控，实机待环境）。
#[cfg(not(windows))]
pub struct CupsBackend {
    timeout: Duration,
}

#[cfg(not(windows))]
impl Default for CupsBackend {
    fn default() -> Self {
        Self { timeout: Duration::from_secs(30) }
    }
}

#[cfg(not(windows))]
impl CupsBackend {
    /// 带超时的子进程运行（stdout 收集；失败统一后端错误语义）
    async fn run(&self, mut cmd: tokio::process::Command) -> Result<String, String> {
        let out = tokio::time::timeout(self.timeout, cmd.output())
            .await
            .map_err(|_| "PRINT-002 后端调用超时".to_string())?
            .map_err(|e| format!("PRINT-002 后端调用失败: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "PRINT-002 后端退出码非零: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }
}

/// `lpstat -d` 输出 → 系统默认打印机名（兼容英文/中文 locale："...destination: NAME" /
/// "系统默认目的地：NAME"；无默认 → None）
#[cfg(not(windows))]
fn parse_default_printer(out: &str) -> Option<String> {
    for line in out.lines() {
        // 中英文冒号均兼容（"destination: NAME" / "目的地：NAME"）
        let Some((_, name)) = line.split_once(':').or_else(|| line.split_once('：')) else {
            continue;
        };
        let name = name.trim();
        if !name.is_empty() && !name.contains(' ') {
            return Some(name.to_string());
        }
    }
    None
}

/// `lpstat` 队列行首词 = job id（"HP-LaserJet-42  user  1024  ..." 形态）
#[cfg(not(windows))]
fn parse_queue_jobs(out: &str) -> HashSet<String> {
    out.lines()
        .filter_map(|l| l.split_whitespace().next().map(|s| s.to_string()))
        .collect()
}

#[cfg(not(windows))]
#[async_trait]
impl PrintBackend for CupsBackend {
    async fn list(&self) -> Result<Vec<PrinterInfo>, String> {
        let out = self.run({
            let mut c = tokio::process::Command::new("lpstat");
            c.arg("-p");
            c
        })
        .await?;
        let def_out = self.run({
            let mut c = tokio::process::Command::new("lpstat");
            c.arg("-d");
            c
        })
        .await?;
        let def = parse_default_printer(&def_out);
        // "printer NAME is idle." / 中文 locale 首词同样为标记词，名称取第二段
        let mut printers = Vec::new();
        for line in out.lines() {
            let Some((_, rest)) = line.split_once(char::is_whitespace) else { continue };
            let mut it = rest.split_whitespace();
            let name = it.next().unwrap_or_default().to_string();
            if name.is_empty() {
                continue;
            }
            let status = it.next().unwrap_or("").trim_matches('.').to_string();
            printers.push(PrinterInfo {
                is_default: def.as_deref() == Some(&name),
                name,
                status,
            });
        }
        Ok(printers)
    }

    async fn submit(
        &self,
        printer: &str,
        title: &str,
        _mime: &str,
        data: &[u8],
    ) -> Result<String, String> {
        use std::process::Stdio;
        use tokio::io::AsyncWriteExt;
        let mut cmd = tokio::process::Command::new("lp");
        cmd.arg("-d").arg(printer).stdin(Stdio::piped()).stdout(Stdio::piped());
        let title = if title.is_empty() { "fabric-print" } else { title };
        cmd.arg("-t").arg(title);
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("PRINT-002 lp 启动失败: {e}"))?;
        // 数据经 stdin 喂入（CUPS 从标准输入读打印内容）
        let mut stdin = child.stdin.take().ok_or("PRINT-002 lp stdin 不可用")?;
        let data = data.to_vec();
        let feed = tokio::spawn(async move {
            stdin.write_all(&data).await.ok();
            stdin.shutdown().await.ok();
        });
        let out = tokio::time::timeout(self.timeout, child.wait_with_output())
            .await
            .map_err(|_| "PRINT-002 提交超时".to_string())?
            .map_err(|e| format!("PRINT-002 提交失败: {e}"))?;
        feed.await.map_err(|e| format!("PRINT-002 数据喂入失败: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "PRINT-002 提交被后端拒绝: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        // stdout："request id is HP-LaserJet-42 (1 file(s))" → job id = HP-LaserJet-42
        let stdout = String::from_utf8_lossy(&out.stdout);
        let id = stdout
            .split("request id is")
            .nth(1)
            .and_then(|s| s.split_whitespace().next())
            .ok_or("PRINT-002 提交响应无法解析")?
            .to_string();
        Ok(id)
    }

    async fn status(&self, job_id: &str) -> Result<JobState, String> {
        let queue = self.run({
            let mut c = tokio::process::Command::new("lpstat");
            c.arg("-o");
            c
        })
        .await?;
        if parse_queue_jobs(&queue).contains(job_id) {
            // 排队中：active 首任务 printing 与 queued 由 CUPS 内部调度，网关统一上报 queued
            return Ok(JobState::Queued);
        }
        let done = self.run({
            let mut c = tokio::process::Command::new("lpstat");
            c.arg("-W").arg("completed");
            c
        })
        .await?;
        if parse_queue_jobs(&done).contains(job_id) {
            return Ok(JobState::Done);
        }
        Err("PRINT-001 任务不存在或已不可见".to_string())
    }
}

/// PrintGw 配置（PF 6.15）：backend 为必填注入——打印后端强依赖本机打印环境，
/// 不进 Registry::builtin() 静默集，部署方/serve [[print]] 显式构造注册
pub struct PrintGwConfig {
    pub backend: Arc<dyn PrintBackend>,
    /// 单任务负载上限（默认 16 MiB，信封上限对齐）
    pub max_job_bytes: usize,
    /// RPM 滑窗限速（0 = 不限）
    pub rpm: u32,
    /// 滑窗时长（默认 60s；测试可调小）
    pub rate_window: Duration,
    /// 会话限额（并发会话承载"并发任务 2"，PF 6.15）
    pub limits: Limits,
}

impl PrintGwConfig {
    /// 以指定后端构造默认配置
    pub fn with_backend(backend: Arc<dyn PrintBackend>) -> Self {
        Self {
            backend,
            max_job_bytes: 16 * 1024 * 1024,
            rpm: 0,
            rate_window: Duration::from_secs(60),
            limits: Limits::default(),
        }
    }
}

/// PrintGw 转换器（部署方经 PrintGw::new(cfg) 构造后显式注册）
pub struct PrintGw {
    cfg: PrintGwConfig,
    window: tokio::sync::Mutex<RateWindow>,
    active: Arc<std::sync::atomic::AtomicUsize>,
}

impl PrintGw {
    pub fn new(cfg: PrintGwConfig) -> Self {
        let window = RateWindow::new(cfg.rpm, cfg.rate_window);
        Self { cfg, window: tokio::sync::Mutex::new(window), active: Arc::default() }
    }

    /// 单请求 RPM 门（0 = 不限；governor 滑窗，对齐 6.8：超限等待至滑出）
    async fn rpm_gate(&self) {
        if self.cfg.rpm > 0 {
            self.window.lock().await.acquire().await;
        }
    }
}

/// 打印机名单模式匹配（对齐 allow.toml 单星通配语义；'*' 单段）
fn mode_allows(mode: &str, printer: &str) -> bool {
    crate::allowfile::glob_single_star(mode, printer)
}

#[async_trait]
impl Converter for PrintGw {
    fn proto(&self) -> &str {
        "/peercap/print/1.0.0"
    }

    fn describe(&self) -> String {
        format!(
            "PrintGw rpm={} max_job={}B 会话上限={}",
            self.cfg.rpm, self.cfg.max_job_bytes, self.cfg.limits.max_sessions
        )
    }

    async fn open(&self, ctx: SessionCtx, mut io: SessionIo) -> Result<(), FabricError> {
        // 并发会话上限（并发任务 2，PF 6.15）
        let _guard = SessionGuard::acquire(&self.active, self.cfg.limits.max_sessions, "PRINT")?;
        // 授权模式 = open 信封 target（调度器 Gate admit 后以 params 原样传入）；空即拒绝（纵深防御）
        if ctx.params.is_empty() {
            return Err(FabricError::Print(
                "PRINT-003 open target 缺失（打印机名单模式，如 HP-* 或 *）".into(),
            ));
        }
        let mode = ctx.params.clone();
        // 本会话 job 表：status 仅可见本会话提交的任务（跨会话 job 不可见，防横向探测）
        let session_jobs: Mutex<HashSet<String>> = Mutex::new(HashSet::new());
        let idle = ctx.limits.idle_timeout;
        loop {
            // 读请求 META 信封（对端关闭 / 空闲超时 → 会话结束）
            let frame = match read_frame(&mut io.reader, idle).await? {
                None => return Ok(()),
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
            let Ok(req) = serde_json::from_slice::<PrintRequest>(&frame.payload) else {
                return Err(FabricError::ProtocolViolation(
                    "NET-003 print 请求信封非法".into(),
                ));
            };
            // 三动作分派；错误信封（PRINT-00x）不中断会话（对齐 HTTP-002 口径）
            let resp = match req.op.as_str() {
                "list" => {
                    self.rpm_gate().await;
                    self.do_list(&mode).await
                }
                "submit" => {
                    self.rpm_gate().await;
                    self.do_submit(&req, &mode, &mut io.reader, idle, &session_jobs).await
                }
                "status" => {
                    self.rpm_gate().await;
                    self.do_status(&req, &session_jobs).await
                }
                other => PrintResponse::err(format!("PRINT-003 未知 op: {other}")),
            };
            let meta = serde_json::to_vec(&resp)
                .map_err(|e| FabricError::Config(format!("响应信封序列化失败: {e}")))?;
            io.writer
                .send(Frame::new(FrameKind::Meta, 0, meta)?)
                .await
                .map_err(|e| FabricError::Io(std::io::Error::other(e.to_string())))?;
            io.writer
                .flush()
                .await
                .map_err(|e| FabricError::Io(std::io::Error::other(e.to_string())))?;
        }
    }

    fn abort(&self, _session_id: &str) {
        // 无长持资源；会话由帧循环自管（backend 任务提交为短时子进程/内存操作）
    }
}

impl PrintGw {
    /// list：backend 全量清单按授权模式过滤（Gate 可见集——名单外打印机不进清单）
    async fn do_list(&self, mode: &str) -> PrintResponse {
        match self.cfg.backend.list().await {
            Ok(all) => {
                let printers: Vec<PrinterInfo> =
                    all.into_iter().filter(|p| mode_allows(mode, &p.name)).collect();
                PrintResponse {
                    ok: true,
                    error: None,
                    printers: Some(printers),
                    job_id: None,
                    state: None,
                }
            }
            Err(e) => PrintResponse::err(format!("PRINT-002 打印机枚举失败: {e}")),
        }
    }

    /// submit：data_len 声明校验（PRINT-003，收完流保持帧同步）→ 读 DATA 帧 →
    /// printer 名单模式裁决（PRINT-001，拒绝不产生任何本机打印动作）→ backend 提交
    async fn do_submit(
        &self,
        req: &PrintRequest,
        mode: &str,
        reader: &mut FramedRead<tokio::io::ReadHalf<crate::converter::RawStream>, crate::frame::FrameCodec>,
        idle: Duration,
        session_jobs: &Mutex<HashSet<String>>,
    ) -> PrintResponse {
        // 数据上限：超出部分丢弃但收完声明长度（帧流同步），回 PRINT-003（会话继续）
        let data = match read_body(reader, req.data_len, self.cfg.max_job_bytes, idle).await {
            Ok(d) => d,
            Err(e) => return PrintResponse::err(e.to_string()),
        };
        if req.data_len > self.cfg.max_job_bytes {
            return PrintResponse::err(format!(
                "PRINT-003 任务数据超限（{} > {}）",
                req.data_len, self.cfg.max_job_bytes
            ));
        }
        if req.printer.is_empty() {
            return PrintResponse::err("PRINT-003 submit 缺少 printer 参数");
        }
        // 名单模式裁决：模式外打印机不可见（PRINT-001，防枚举防滥用）
        if !mode_allows(mode, &req.printer) {
            return PrintResponse::err(format!(
                "PRINT-001 打印机不可见或不存在: {}",
                req.printer
            ));
        }
        match self
            .cfg
            .backend
            .submit(&req.printer, &req.title, &req.mime, &data)
            .await
        {
            Ok(job_id) => {
                session_jobs.lock().expect("poisoned").insert(job_id.clone());
                PrintResponse { ok: true, error: None, printers: None, job_id: Some(job_id), state: None }
            }
            Err(e) => PrintResponse::err(format!("PRINT-002 任务提交失败: {e}")),
        }
    }

    /// status：job_id 须为本会话提交（跨会话不可见 = PRINT-001）→ backend 查询
    async fn do_status(&self, req: &PrintRequest, session_jobs: &Mutex<HashSet<String>>) -> PrintResponse {
        if req.job_id.is_empty() {
            return PrintResponse::err("PRINT-003 status 缺少 job_id 参数");
        }
        if !session_jobs.lock().expect("poisoned").contains(&req.job_id) {
            return PrintResponse::err(format!("PRINT-001 任务不可见或不存在: {}", req.job_id));
        }
        match self.cfg.backend.status(&req.job_id).await {
            Ok(state) => PrintResponse { ok: true, error: None, printers: None, job_id: None, state: Some(state) },
            Err(e) => PrintResponse::err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::converter::SessionStats;
    use crate::frame::{FrameCodec, FLAG_EOM};
    use crate::peer::PeerId;
    use futures::{SinkExt, StreamExt};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{ReadHalf, WriteHalf};
    use tokio_util::codec::{FramedRead, FramedWrite};

    /// mock 打印后端：两台打印机（HP 名单内 + Canon 名单外）+ 内存任务状态机
    /// （queued → printing → done）；submit 计数器供"未授权零打印动作"断言
    struct MockBackend {
        submit_count: AtomicUsize,
        jobs: Mutex<std::collections::HashMap<String, (JobState, usize)>>,
        seq: AtomicUsize,
    }

    impl MockBackend {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                submit_count: AtomicUsize::new(0),
                jobs: Mutex::new(std::collections::HashMap::new()),
                seq: AtomicUsize::new(0),
            })
        }
    }

    #[async_trait]
    impl PrintBackend for MockBackend {
        async fn list(&self) -> Result<Vec<PrinterInfo>, String> {
            Ok(vec![
                PrinterInfo { name: "HP-LaserJet-1".into(), is_default: true, status: "idle".into() },
                PrinterInfo { name: "Canon-MX922".into(), is_default: false, status: "ready".into() },
            ])
        }

        async fn submit(
            &self,
            printer: &str,
            _title: &str,
            _mime: &str,
            _data: &[u8],
        ) -> Result<String, String> {
            if printer == "HP-LaserJet-1" {
                let n = self.seq.fetch_add(1, Ordering::SeqCst);
                let id = format!("job-{n}");
                // 状态机：queued → printing（首次 status 询问后）→ done（第二次后）
                self.jobs.lock().unwrap().insert(id.clone(), (JobState::Queued, 0));
                self.submit_count.fetch_add(1, Ordering::SeqCst);
                Ok(id)
            } else {
                Err(format!("未知打印机 {printer}"))
            }
        }

        async fn status(&self, job_id: &str) -> Result<JobState, String> {
            let mut jobs = self.jobs.lock().unwrap();
            let Some((state, asked)) = jobs.get_mut(job_id) else {
                return Err("任务不存在".into());
            };
            let s = *state;
            *asked += 1;
            if s == JobState::Queued && *asked >= 1 {
                *state = JobState::Printing;
            } else if s == JobState::Printing && *asked >= 2 {
                *state = JobState::Done;
            }
            Ok(s)
        }
    }

    fn ctx(params: &str, session_id: u64) -> SessionCtx {
        SessionCtx {
            session_id,
            peer: PeerId::new("12D3KooWPeer"),
            proto: "/peercap/print/1.0.0".into(),
            params: params.into(),
            limits: Limits::default(),
            stats: Arc::new(SessionStats::default()),
            on_violation: None,
        }
    }

    type TestW = FramedWrite<WriteHalf<tokio::io::DuplexStream>, FrameCodec>;
    type TestR = FramedRead<ReadHalf<tokio::io::DuplexStream>, FrameCodec>;

    /// 启动一次会话：duplex 模拟对端子流，converter 后台运行
    async fn drive(
        g: PrintGw,
        params: &str,
        sid: u64,
    ) -> (TestW, TestR, tokio::task::JoinHandle<Result<(), FabricError>>) {
        let params = params.to_string();
        let (a, b) = tokio::io::duplex(64 * 1024);
        let io = SessionIo::new(Box::new(b));
        let handle = tokio::spawn(async move { g.open(ctx(&params, sid), io).await });
        let (ar, aw) = tokio::io::split(a);
        (FramedWrite::new(aw, FrameCodec), FramedRead::new(ar, FrameCodec), handle)
    }

    /// 客户端发请求信封 + data（DATA 帧 EOM）
    async fn send_request(w: &mut TestW, req: &PrintRequest, data: &[u8]) {
        w.send(Frame::new(FrameKind::Meta, 0, serde_json::to_vec(req).unwrap()).unwrap())
            .await
            .unwrap();
        if !data.is_empty() {
            w.send(Frame::new(FrameKind::Data, FLAG_EOM, data.to_vec()).unwrap())
                .await
                .unwrap();
        }
    }

    /// 客户端读响应信封
    async fn read_response(r: &mut TestR) -> PrintResponse {
        for _ in 0..5 {
            let f = r.next().await.unwrap().unwrap();
            if f.kind == FrameKind::Meta {
                return serde_json::from_slice(&f.payload).unwrap();
            }
        }
        panic!("no meta response");
    }

    async fn close_session(mut w: TestW, handle: tokio::task::JoinHandle<Result<(), FabricError>>) {
        w.send(Frame::close("test done").unwrap()).await.unwrap();
        drop(w);
        handle.await.unwrap().unwrap();
    }

    // ---------- 纯函数：名单模式匹配 ----------

    #[test]
    fn mode_single_star_and_literal() {
        assert!(mode_allows("HP-*", "HP-LaserJet-1"));
        assert!(!mode_allows("HP-*", "Canon-MX922"));
        assert!(mode_allows("*", "anything"));
        assert!(mode_allows("HP-LaserJet-1", "HP-LaserJet-1"), "无 * 全等");
        assert!(!mode_allows("HP-LaserJet-1", "HP-LaserJet-2"));
    }

    // ---------- 端到端（mock backend + duplex 帧驱动） ----------

    /// TC-F-B3-03：list 仅可见集——mode="HP-*" 时名单外打印机不进清单
    #[tokio::test]
    async fn e2e_list_filtered_by_gate_visible_set() {
        let g = PrintGw::new(PrintGwConfig::with_backend(MockBackend::new()));
        let (mut w, mut r, handle) = drive(g, "HP-*", 1).await;
        send_request(&mut w, &PrintRequest { op: "list".into(), printer: String::new(), title: String::new(), mime: String::new(), data_len: 0, job_id: String::new() }, b"").await;
        let resp = read_response(&mut r).await;
        assert!(resp.ok);
        let list = resp.printers.unwrap();
        assert_eq!(list.len(), 1, "mode=HP-* 应只回 HP 系打印机");
        assert_eq!(list[0].name, "HP-LaserJet-1");
        assert!(list[0].is_default);
        assert_eq!(list[0].status, "idle");
        // mode="*" 的新会话应看到全量清单（授权模式为会话级，open 信封 target 决定可见集）
        let g2 = PrintGw::new(PrintGwConfig::with_backend(MockBackend::new()));
        let (mut w2, mut r2, h2) = drive(g2, "*", 11).await;
        send_request(&mut w2, &PrintRequest { op: "list".into(), printer: String::new(), title: String::new(), mime: String::new(), data_len: 0, job_id: String::new() }, b"").await;
        let resp2 = read_response(&mut r2).await;
        assert_eq!(resp2.printers.unwrap().len(), 2, "mode=* 应全量可见");
        close_session(w2, h2).await;
        close_session(w, handle).await;
    }

    /// TC-F-B3-04：submit 授权成功返回 job_id；status 轮询 queued → printing → done
    #[tokio::test]
    async fn e2e_submit_then_status_lifecycle() {
        let g = PrintGw::new(PrintGwConfig::with_backend(MockBackend::new()));
        let (mut w, mut r, handle) = drive(g, "HP-*", 2).await;
        send_request(
            &mut w,
            &PrintRequest {
                op: "submit".into(),
                printer: "HP-LaserJet-1".into(),
                title: "季度报告".into(),
                mime: "application/pdf".into(),
                data_len: 5,
                job_id: String::new(),
            },
            b"hello",
        )
        .await;
        let resp = read_response(&mut r).await;
        assert!(resp.ok, "授权提交应成功: {:?}", resp.error);
        let job = resp.job_id.unwrap();
        // status 轮询三态
        let mut states = Vec::new();
        for _ in 0..3 {
            send_request(&mut w, &PrintRequest { op: "status".into(), printer: String::new(), title: String::new(), mime: String::new(), data_len: 0, job_id: job.clone() }, b"").await;
            let s = read_response(&mut r).await;
            states.push(s.state.unwrap());
        }
        assert_eq!(states, vec![JobState::Queued, JobState::Printing, JobState::Done]);
        close_session(w, handle).await;
    }

    /// TC-F-B3-05：submit 名单外打印机 PRINT-001；不产生本机打印动作（submit 计数 = 0）
    #[tokio::test]
    async fn e2e_submit_outside_list_print001_no_action() {
        let backend = MockBackend::new();
        let g = PrintGw::new(PrintGwConfig::with_backend(backend.clone()));
        let (mut w, mut r, handle) = drive(g, "HP-*", 3).await;
        send_request(
            &mut w,
            &PrintRequest {
                op: "submit".into(),
                printer: "Canon-MX922".into(),
                title: String::new(),
                mime: String::new(),
                data_len: 3,
                job_id: String::new(),
            },
            b"abc",
        )
        .await;
        let resp = read_response(&mut r).await;
        assert!(!resp.ok);
        assert!(resp.error.unwrap().contains("PRINT-001"));
        assert_eq!(backend.submit_count.load(Ordering::SeqCst), 0, "未授权不得产生本机打印动作");
        // 会话继续：名单内打印机仍可提交
        send_request(&mut w, &PrintRequest { op: "submit".into(), printer: "HP-LaserJet-1".into(), title: String::new(), mime: String::new(), data_len: 3, job_id: String::new() }, b"abc").await;
        assert!(read_response(&mut r).await.ok);
        close_session(w, handle).await;
    }

    /// status 跨会话 job 不可见（PRINT-001，防横向探测）
    #[tokio::test]
    async fn e2e_status_cross_session_hidden() {
        let backend = MockBackend::new();
        // 会话 1 提交任务
        let g1 = PrintGw::new(PrintGwConfig::with_backend(backend.clone()));
        let (mut w1, mut r1, h1) = drive(g1, "*", 1).await;
        send_request(&mut w1, &PrintRequest { op: "submit".into(), printer: "HP-LaserJet-1".into(), title: String::new(), mime: String::new(), data_len: 1, job_id: String::new() }, b"x").await;
        let job = read_response(&mut r1).await.job_id.unwrap();
        close_session(w1, h1).await;
        // 会话 2 查询该 job → PRINT-001
        let g2 = PrintGw::new(PrintGwConfig::with_backend(backend));
        let (mut w2, mut r2, h2) = drive(g2, "*", 2).await;
        send_request(&mut w2, &PrintRequest { op: "status".into(), printer: String::new(), title: String::new(), mime: String::new(), data_len: 0, job_id: job }, b"").await;
        let resp = read_response(&mut r2).await;
        assert!(resp.error.unwrap().contains("PRINT-001"), "跨会话 job 不可见");
        close_session(w2, h2).await;
    }

    /// data 超限：PRINT-003 且会话继续（对齐 HTTP-413 收流同步口径）
    #[tokio::test]
    async fn e2e_submit_over_limit_print003_session_continues() {
        let backend = MockBackend::new();
        let mut cfg = PrintGwConfig::with_backend(backend);
        cfg.max_job_bytes = 1024;
        let g = PrintGw::new(cfg);
        let (mut w, mut r, handle) = drive(g, "HP-*", 4).await;
        // META 声明 4096 > 上限 1024，分 4 帧 DATA 发送（末帧 EOM）
        send_request(&mut w, &PrintRequest { op: "submit".into(), printer: "HP-LaserJet-1".into(), title: String::new(), mime: String::new(), data_len: 4096, job_id: String::new() }, b"").await;
        for i in 0..4u8 {
            let last = i == 3;
            let flags = if last { FLAG_EOM } else { 0 };
            w.send(Frame::new(FrameKind::Data, flags, vec![i; 1024]).unwrap()).await.unwrap();
        }
        let resp = read_response(&mut r).await;
        assert!(resp.error.unwrap().contains("PRINT-003"), "超限应回 PRINT-003");
        // 会话继续：正常 list 仍可服务
        send_request(&mut w, &PrintRequest { op: "list".into(), printer: String::new(), title: String::new(), mime: String::new(), data_len: 0, job_id: String::new() }, b"").await;
        assert!(read_response(&mut r).await.ok);
        close_session(w, handle).await;
    }

    /// 未知 op / 缺参数 → PRINT-003（会话继续）；信封 JSON 非法 → NET-003 断连
    #[tokio::test]
    async fn e2e_unknown_op_print003_bad_json_net003() {
        let g = PrintGw::new(PrintGwConfig::with_backend(MockBackend::new()));
        let (mut w, mut r, handle) = drive(g, "HP-*", 5).await;
        send_request(&mut w, &PrintRequest { op: "wipe".into(), printer: String::new(), title: String::new(), mime: String::new(), data_len: 0, job_id: String::new() }, b"").await;
        let resp = read_response(&mut r).await;
        assert!(resp.error.unwrap().contains("PRINT-003 未知 op"));
        // 会话继续后发非法信封 → NET-003 断连（handle 返回 ProtocolViolation）
        w.send(Frame::new(FrameKind::Meta, 0, b"not-json".to_vec()).unwrap()).await.unwrap();
        let err = handle.await.unwrap().unwrap_err();
        assert!(err.to_string().contains("NET-003"));
    }

    /// open 空 target（未过 Gate 的纵深防御路径）→ PRINT-003 断连
    #[tokio::test]
    async fn open_empty_params_rejected() {
        let g = PrintGw::new(PrintGwConfig::with_backend(MockBackend::new()));
        let (a, b) = tokio::io::duplex(4096);
        let io = SessionIo::new(Box::new(b));
        let handle = tokio::spawn(async move { g.open(ctx("", 9), io).await });
        let err = handle.await.unwrap().unwrap_err();
        assert!(err.to_string().contains("PRINT-003"));
        drop(a);
    }

    /// TC-F-B3-06：RPM 滑窗限速（governor 对齐 6.8 口径）——窗口内第 3 请求被延迟至滑出
    #[tokio::test]
    async fn e2e_rpm_sliding_window_delays_third() {
        let mut cfg = PrintGwConfig::with_backend(MockBackend::new());
        cfg.rpm = 2;
        cfg.rate_window = Duration::from_millis(400);
        let g = PrintGw::new(cfg);
        let (mut w, mut r, handle) = drive(g, "*", 6).await;
        let t0 = std::time::Instant::now();
        for _ in 0..3 {
            send_request(&mut w, &PrintRequest { op: "list".into(), printer: String::new(), title: String::new(), mime: String::new(), data_len: 0, job_id: String::new() }, b"").await;
            assert!(read_response(&mut r).await.ok);
        }
        assert!(
            t0.elapsed() >= Duration::from_millis(380),
            "第 3 请求应被限速延迟: {:?}",
            t0.elapsed()
        );
        close_session(w, handle).await;
    }

    /// 响应 DATA 分片回归：submit data 跨多帧（多帧 DATA 组装，末帧 EOM）仍完整到达
    #[tokio::test]
    async fn e2e_submit_multi_frame_data() {
        let backend = MockBackend::new();
        let g = PrintGw::new(PrintGwConfig::with_backend(backend.clone()));
        let (mut w, mut r, handle) = drive(g, "HP-*", 7).await;
        let data = vec![7u8; 2048];
        send_request(
            &mut w,
            &PrintRequest {
                op: "submit".into(),
                printer: "HP-LaserJet-1".into(),
                title: String::new(),
                mime: String::new(),
                data_len: data.len(),
                job_id: String::new(),
            },
            b"",
        )
        .await;
        // 手动两帧 DATA（各 1024，末帧 EOM）——send_request 仅承载单帧 EOM
        w.send(Frame::new(FrameKind::Data, 0, data[..1024].to_vec()).unwrap()).await.unwrap();
        w.send(Frame::new(FrameKind::Data, FLAG_EOM, data[1024..].to_vec()).unwrap()).await.unwrap();
        let resp = read_response(&mut r).await;
        assert!(resp.ok, "多帧 data 提交应成功: {:?}", resp.error);
        assert_eq!(backend.submit_count.load(Ordering::SeqCst), 1);
        close_session(w, handle).await;
    }

    // ---------- CupsBackend 解析函数（纯函数，Windows 门控外） ----------

    #[cfg(not(windows))]
    #[test]
    fn cups_parse_default_printer() {
        assert_eq!(
            parse_default_printer("system default destination: HP-LaserJet-1\n"),
            Some("HP-LaserJet-1".into())
        );
        assert_eq!(parse_default_printer("系统默认目的地：HP-LaserJet-1\n"), Some("HP-LaserJet-1".into()));
        assert_eq!(parse_default_printer("no system default destination\n"), None);
    }

    #[cfg(not(windows))]
    #[test]
    fn cups_parse_queue_jobs() {
        let out = "HP-LaserJet-1-42  thking  1024  Tue 01 Jan 2026 10:00:00\nHP-LaserJet-1-43  thking  2048  ...\n";
        let jobs = parse_queue_jobs(out);
        assert!(jobs.contains("HP-LaserJet-1-42") && jobs.contains("HP-LaserJet-1-43"));
        assert!(!jobs.contains("HP-LaserJet-1-99"));
    }
}
