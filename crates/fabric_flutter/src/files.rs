//! fs 绑定包（plan 批次②步骤2）：`/peercap/fs/1.0.0` 文件传输转换器（blockstream 承载）。
//!
//! 接收（FsConverter::open）：预读 BEGIN 判 512MiB 软限（决议 2/plan Risk 表）——
//! 超限发 Rejected 事件 + open 返回 Err（**不发 CLOSE 帧** → 发送端 send_file 读到
//! EOF 确定性失败，v1 口径见执行文档）；未超限经 ReplayRaw 重放 BEGIN 线字节后
//! recv_file（逐块 sha256 校验 + ACK 高水位），完成发 Done。
//! 发送（fs_send）：反查地址 + open_tunnel_stream（target=文件名）+ blockstream
//! send_file + 100ms 进度轮询（stats.add_tx → Progress 事件）。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use fabric::{
    recv_file, send_file, short_id_of, Begin, BlockStreamConfig, Converter, FabricError, Frame,
    FrameCodec, FrameKind, InMemoryResumeStore, Registry, ResumeKey, ResumeStore, SessionCtx,
    SessionIo, SessionStats,
};
use futures::StreamExt;
use tokio::io::AsyncWriteExt;
use tokio_util::bytes::BytesMut;
use tokio_util::codec::Encoder;

use crate::bus::Bus;
use crate::frb_generated::StreamSink;

/// 协议名（上层 fs Converter 注册名；Gate target = 规范化相对路径）
pub const FS_PROTO: &str = "/peercap/fs/1.0.0";

/// 接收端软限（决议 2：512MiB；plan Risk 表「blockstream 大文件内存/1TiB 上限」）
pub const SOFT_LIMIT_BYTES: u64 = 512 * 1024 * 1024;

/// 出站拨号/传输超时
const SEND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// 传输事件（TRANSFER_BUS 承载；job_id 关联双端，Dart 按 job_id 去重）
/// peer = 对端设备代码（发送/接收视角均指对方；气泡/会话定位用）
#[derive(Debug, Clone)]
pub enum TransferEvent {
    /// 进度（100ms 轮询；bytes = 本端已发送/已接收字节）
    Progress { job_id: String, peer: String, name: String, bytes: u64, total: u64 },
    /// 完成（sha256 全块校验通过；双端各发一条，同 job_id）
    Done { job_id: String, peer: String, name: String, bytes: u64 },
    /// 失败（传输中断/校验失败/会话异常）
    Failed { job_id: String, peer: String, name: String, reason: String },
    /// 接收端软限拒绝（512MiB；不落盘，发送端确定性失败）
    Rejected { job_id: String, peer: String, name: String, reason: String },
}

/// 传输事件总线（进程级：发送端 fs_send 与接收端 FsConverter 共用）
static TRANSFER_BUS: OnceLock<Bus<TransferEvent>> = OnceLock::new();

/// 接收目录（决议 2：默认 ~/Downloads/Swallowdesk；设置页运行期可改经 set_recv_dir）
static RECV_DIR: OnceLock<std::sync::RwLock<PathBuf>> = OnceLock::new();

/// init 装配入口（api.rs init_with_ports 调用；幂等——外部已设置则保留，
/// 测试/设置页可先于 init 显式注入；frb ignore：非 Dart 面）
#[flutter_rust_bridge::frb(ignore)]
pub fn init_recv_dir(dir: PathBuf) {
    let _ = RECV_DIR.set(std::sync::RwLock::new(dir));
}

/// 默认接收目录（决议 2：HOME/Downloads/Swallowdesk；无 HOME 回退系统临时目录；frb ignore）
#[flutter_rust_bridge::frb(ignore)]
pub fn default_recv_dir() -> PathBuf {
    let home = std::env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    home.join("Downloads").join("Swallowdesk")
}

/// 当前接收目录快照
fn recv_dir_now() -> PathBuf {
    RECV_DIR
        .get()
        .map(|l| l.read().unwrap().clone())
        .unwrap_or_else(default_recv_dir)
}

/// 更改接收目录（设置页调用；未 init 报错）
pub fn set_recv_dir(dir: String) -> anyhow::Result<()> {
    RECV_DIR
        .get()
        .ok_or_else(|| anyhow::anyhow!("基座节点未初始化，请先调用 init"))?
        .write()
        .unwrap()
        .clone_from(&PathBuf::from(dir));
    Ok(())
}

/// 查询接收目录（设置页展示用）
pub fn get_recv_dir() -> anyhow::Result<String> {
    Ok(recv_dir_now().to_string_lossy().to_string())
}

/// fs 接收转换器：BEGIN 预读 + 软限 + 重放装配 + recv_file 落盘
pub struct FsConverter {
    /// 断点续传状态（v1 进程内；跨进程恢复属 follow-up，接口语义完整保留）
    store: Arc<dyn ResumeStore>,
}

impl FsConverter {
    /// （frb ignore：Dart 面只经顶层 fs_send/事件流操作，实例不跨 FFI）
    #[flutter_rust_bridge::frb(ignore)]
    pub fn new() -> Self {
        Self { store: Arc::new(InMemoryResumeStore::default()) }
    }
}

#[async_trait]
impl Converter for FsConverter {
    fn proto(&self) -> &str {
        FS_PROTO
    }

    fn describe(&self) -> String {
        format!("fs 文件传输（接收目录 {}，软限 {SOFT_LIMIT_BYTES} 字节）", recv_dir_now().display())
    }

    /// 拨入会话：预读 BEGIN → 软限判定 → 重放装配 → recv_file（open 返回即会话结束）
    async fn open(&self, ctx: SessionCtx, io: SessionIo) -> Result<(), FabricError> {
        // 对端设备代码（事件气泡/会话定位；fallback 原串与 chat 事件同口径）
        let peer = short_id_of(ctx.peer.as_str())
            .unwrap_or_else(|| ctx.peer.as_str().to_string());
        let SessionIo { mut reader, writer } = io;
        // 1. 预读首帧 BEGIN（META）；CLOSE = 发送端取消；BEGIN 前杂帧忽略（软限预读窗口）
        let begin_frame = loop {
            match reader.next().await {
                Some(Ok(f)) => match f.kind {
                    FrameKind::Meta => break f,
                    FrameKind::Close => {
                        return Err(FabricError::Handshake("发送端在 BEGIN 前关闭".into()));
                    }
                    _ => continue,
                },
                Some(Err(e)) => return Err(e.into()), // FrameError → FabricError（#[from]）
                None => return Err(FabricError::Handshake("发送端未发 BEGIN 即断开".into())),
            }
        };
        let begin = Begin::parse(&begin_frame.payload)?;
        let key = resume_key_of(&begin)?;
        let (job_id, name) = (begin.job_id.clone(), key.path.clone());

        // 2. 软限判定（决议 2：512MiB）：发 Rejected 事件 + open 返回 Err；
        //    **不发 CLOSE** → 会话层关闭子流 → 发送端读 EOF 确定性失败（v1 口径）
        if begin.total_len > SOFT_LIMIT_BYTES {
            transfer_bus().publish(TransferEvent::Rejected {
                job_id: job_id.clone(),
                peer: peer.clone(),
                name: name.clone(),
                reason: format!("{} 字节超出接收上限 {SOFT_LIMIT_BYTES} 字节", begin.total_len),
            });
            return Err(FabricError::Fs(format!(
                "FS-004 超接收软限（{name} {} 字节）",
                begin.total_len
            )));
        }

        // 3. 重放装配：已消费的 BEGIN 帧重编码为线字节作 prefix，半部重组还原字节流
        let replay = ReplayRaw::new(&begin_frame, reader.into_inner(), writer.into_inner())?;

        // 4. 落盘 sink（断点水位定位；v1 store 进程内，跨进程恢复属 follow-up）
        let watermark = self.store.watermark(&key).unwrap_or(0) as u64;
        let (file, _) = open_sink(&recv_dir_now(), &name, watermark)?;
        let sink = tokio::fs::File::from_std(file);

        // 5. recv_file：逐块 sha256 校验 + ACK 高水位 + 完成后接收端发 CLOSE
        let stats = ctx.stats.clone();
        let progress = spawn_progress(
            stats.clone(),
            begin.total_len,
            job_id.clone(),
            peer.clone(),
            name.clone(),
        );
        let res = recv_file(
            SessionIo::new(Box::new(replay)),
            sink,
            self.store.clone(),
            stats,
            None,
        )
        .await;
        progress.abort();
        let (_, mut sink) = res?;
        // 6. 落盘收尾：flush + sync，确保发送端 fs_send 返回后文件完整可读
        sink.flush().await?;
        sink.sync_all().await?;

        // 7. 终值进度（补齐 100ms 轮询错过的尾部）+ Done（job_id 双端同源 BEGIN）
        emit_final_progress(&ctx.stats, &job_id, &peer, &name, begin.total_len);
        transfer_bus().publish(TransferEvent::Done { job_id, peer, name, bytes: begin.total_len });
        Ok(())
    }

    /// Gate 撤回强拆（FR-SESS-08）：v1 会话随 recv_file 阻塞调用自管，
    /// 中断由子流关闭传导（执行文档记录）
    fn abort(&self, _session_id: &str) {}
}

/// 进程级传输总线句柄
pub(crate) fn transfer_bus() -> &'static Bus<TransferEvent> {
    TRANSFER_BUS.get_or_init(|| Bus::new(256))
}

/// init 注册入口（api.rs init_with_ports 装配时调用）
pub(crate) fn init_state(conv: Arc<FsConverter>, registry: &mut Registry) -> anyhow::Result<()> {
    registry
        .register(conv.clone())
        .map_err(|e| anyhow::anyhow!("fs 转换器注册失败: {e}"))?;
    Ok(())
}

/// 测试与 Rust 侧消费钩子（Dart 走 subscribe_transfer_events 流）
#[flutter_rust_bridge::frb(ignore)]
pub fn subscribe_transfer_bus(
) -> anyhow::Result<tokio::sync::broadcast::Receiver<TransferEvent>> {
    Ok(transfer_bus().subscribe())
}

/// Dart 侧传输事件流（OS 线程阻塞转发，api.rs subscribe_events 同款模式）
pub fn subscribe_transfer_events(sink: StreamSink<TransferEvent>) -> anyhow::Result<()> {
    let mut rx = subscribe_transfer_bus()?;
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

/// 发送本地文件到对端（单文件；落盘位置 = 对端设置页「默认接受文件目录」）
pub async fn fs_send(short_id: String, local_path: String) -> anyhow::Result<String> {
    // 元数据先于拨号：本地文件不可读时快速失败（无事件）
    let src = PathBuf::from(&local_path);
    let meta =
        std::fs::metadata(&src).map_err(|e| anyhow::anyhow!("文件不可读 {local_path}: {e}"))?;
    let name = src
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .ok_or_else(|| anyhow::anyhow!("路径缺少文件名: {local_path}"))?;
    let total = meta.len();
    let job_id = next_id("job");
    let key = ResumeKey::new(&job_id, &name).map_err(|e| anyhow::anyhow!("{e}"))?;
    let begin = Begin::new(&key, total);

    // 反查地址 + 出站拨号（target=文件名；离线/Gate 拒绝在此确定性失败，不产生事件）
    let node = crate::api::node()?;
    let addr = crate::api::peer_addr_of(&node, &short_id, SEND_TIMEOUT).await?;
    let io = node.open_tunnel_stream(&addr, FS_PROTO, &name, SEND_TIMEOUT).await?;

    // send_file：BEGIN → 续传握手 → 逐块发送（sha256 + ACK 窗口 4）；失败收敛为 Failed 事件
    let stats = Arc::new(SessionStats::default());
    let file = tokio::fs::File::open(&src).await.map_err(|e| anyhow::anyhow!("文件打开失败: {e}"))?;
    let progress = spawn_progress(
        stats.clone(),
        total,
        job_id.clone(),
        short_id.clone(),
        name.clone(),
    );
    let res = send_file(io, file, begin, BlockStreamConfig::default(), stats.clone(), None).await;
    progress.abort();
    match res {
        Ok(()) => {
            emit_final_progress(&stats, &job_id, &short_id, &name, total);
            transfer_bus().publish(TransferEvent::Done {
                job_id: job_id.clone(),
                peer: short_id.clone(),
                name: name.clone(),
                bytes: total,
            });
            Ok(job_id)
        }
        Err(e) => {
            transfer_bus().publish(TransferEvent::Failed {
                job_id: job_id.clone(),
                peer: short_id.clone(),
                name: name.clone(),
                reason: e.to_string(),
            });
            Err(anyhow::anyhow!("发送失败: {e}"))
        }
    }
}

// ---------- id 与进度工具 ----------

static ID_SEQ: AtomicU64 = AtomicU64::new(0);

/// uuid 形态 job id（时间纳秒 + 进程内序号；不引入 uuid 依赖）
fn next_id(prefix: &str) -> String {
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("{prefix}:{n:x}-{}", ID_SEQ.fetch_add(1, Ordering::Relaxed))
}

/// 100ms 进度轮询任务（stats.tx/rx 取大者 → Progress 事件；调用方 abort 收尾）
pub(crate) fn spawn_progress(
    stats: Arc<SessionStats>,
    total: u64,
    job_id: String,
    peer: String,
    name: String,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut last = 0u64;
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            let (tx, rx) = stats.snapshot();
            let cur = tx.max(rx);
            if cur != last {
                last = cur;
                transfer_bus().publish(TransferEvent::Progress {
                    job_id: job_id.clone(),
                    peer: peer.clone(),
                    name: name.clone(),
                    bytes: cur,
                    total,
                });
            }
        }
    })
}

/// 终值进度补发：100ms 轮询可能错过传输尾部（<100ms 即完成时无任何轮询事件），
/// 完成/失败事件前补发一条当前快照（bytes=0 不发，避免空进度噪音）
pub(crate) fn emit_final_progress(
    stats: &Arc<SessionStats>,
    job_id: &str,
    peer: &str,
    name: &str,
    total: u64,
) {
    let (tx, rx) = stats.snapshot();
    let cur = tx.max(rx);
    if cur > 0 {
        transfer_bus().publish(TransferEvent::Progress {
            job_id: job_id.to_string(),
            peer: peer.to_string(),
            name: name.to_string(),
            bytes: cur,
            total,
        });
    }
}

/// BEGIN 线字节重放流：recv_file 契约要求自读 BEGIN（META 帧），软限预读已消费——
/// 重放 prefix 后接 rejoined halves 组装再投喂 recv_file。
pub(crate) struct ReplayRaw {
    prefix: Vec<u8>,
    pos: usize,
    inner: fabric::RawStream,
}

impl ReplayRaw {
    /// （frb ignore：内部流重组工具，非跨 FFI 面）
    #[flutter_rust_bridge::frb(ignore)]
    pub fn new(
        begin_frame: &Frame,
        reader: tokio::io::ReadHalf<fabric::RawStream>,
        writer: tokio::io::WriteHalf<fabric::RawStream>,
    ) -> Result<Self, FabricError> {
        let mut codec = FrameCodec;
        let mut buf = BytesMut::new();
        codec
            .encode(begin_frame.clone(), &mut buf)
            .map_err(|e| FabricError::Config(format!("fs: BEGIN 重放编码失败 {e}")))?;
        // 半部重组：into_inner 后 unsplit 还原原始字节流（RawStream = Box<dyn AsyncReadWrite>）
        Ok(Self {
            prefix: buf.to_vec(),
            pos: 0,
            inner: reader.unsplit(writer),
        })
    }
}

impl tokio::io::AsyncRead for ReplayRaw {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.pos < self.prefix.len() {
            let n = buf.remaining().min(self.prefix.len() - self.pos);
            let end = self.pos + n;
            buf.put_slice(&self.prefix[self.pos..end]);
            self.pos = end;
            return std::task::Poll::Ready(Ok(()));
        }
        std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl tokio::io::AsyncWrite for ReplayRaw {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// 落盘 sink 装配：watermark 定位（续传）+ 目录创建；返回 (文件, 起点 watermark)
pub(crate) fn open_sink(dir: &std::path::Path, name: &str, watermark: u64) -> std::io::Result<(std::fs::File, u64)> {
    let dst = dir.join(name);
    if let Some(p) = dst.parent() {
        std::fs::create_dir_all(p)?;
    }
    // watermark==0 视为新传输截断写；>0 续传定位（块对齐偏移）
    let mut opt = std::fs::OpenOptions::new();
    opt.create(true).write(true);
    if watermark == 0 {
        opt.truncate(true);
    }
    let mut f = opt.open(&dst)?;
    if watermark > 0 {
        use std::io::Seek;
        use std::io::SeekFrom;
        f.seek(SeekFrom::Start(watermark * fabric::BLOCK_SIZE as u64))?;
    }
    Ok((f, watermark))
}

/// 接收端 resume key 重建（Begin 语义拆出；Store 断点水位查询用）
pub(crate) fn resume_key_of(begin: &Begin) -> Result<ResumeKey, FabricError> {
    ResumeKey::new(&begin.job_id, &begin.path)
        .map_err(|e| FabricError::Config(format!("fs: resume key 非法 {e}")))
}

/// 会话上下文构造（duplex 测试共用）
#[flutter_rust_bridge::frb(ignore)]
pub fn test_ctx(peer: &str, params: &str) -> SessionCtx {
    crate::chat::test_ctx(peer, FS_PROTO, params)
}
