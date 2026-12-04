//! BlockStream 文件块流机制（FR-CONV-07 / PF 6.7）
//!
//! 上层 `/peercap/fs/1.0.0`（上层维护）的传输载体——基座只提供「帧与校验机制」，
//! **不单列协议名、不注册进 Registry**（PF 附录B 注）；目录浏览等 op 语义由上层定义。
//!
//! 机制要素：
//! - 256 KiB 块 + SHA-256 逐块校验；发送端在途块 ≤ ACK 窗口 4（接收端累计 ACK）；
//! - 发送端按块重传（无进展超时触发）；
//! - 断点续传键 = `(job-id, 规范化路径, 块序号)`，job-id 由上层生成、META 信封承载、
//!   跨重连稳定（PSR-S3-04 定稿）；未完成状态由上层经 [`ResumeStore`] 持久化；
//! - 错误段位 FS-001（路径越界）/ FS-002（校验失败）/ FS-003（块序号非法）。
//!
//! 线上格式（统一帧内承载，PF 5.2）：
//! - BEGIN：META 帧，payload = JSON [`Begin`]（job-id / 规范化路径 / 总字节数）；
//! - 块：DATA 帧，payload = `[0x01][seq u32 LE][sha256 32B][块数据 ≤256 KiB]`；
//! - ACK：ACK 帧，payload = `[watermark u32 LE]`（累计已校验块数；首答即续传起点）；
//! - 完成：块数达总块数后接收端发 CLOSE("fs complete")，发送端全部确认即结束。

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::{SinkExt, StreamExt};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::Notify;

use crate::converter::SessionIo;
use crate::error::FabricError;
use crate::frame::{Frame, FrameKind};

/// 块大小 256 KiB（PF 6.7）
pub const BLOCK_SIZE: usize = 256 * 1024;
/// 发送端在途块上限 = 接收端 ACK 窗口（PF 6.7）
pub const ACK_WINDOW: u32 = 4;
/// 块 DATA 帧子协议消息类型（payload 首字节）
const MSG_BLK: u8 = 0x01;
/// 无进展重传间隔默认值（发送端按块重传）
pub const RETRANSMIT_DEFAULT: Duration = Duration::from_secs(1);
/// BEGIN total_len 合理上限（1 TiB）：防恶意超大声明撑爆块数/水位计算（FS-001 拒绝）
pub const MAX_TOTAL_LEN: u64 = 1024 * 1024 * 1024 * 1024;

/// 块流参数（PF 6.7 现状值；上层可调重传间隔）
#[derive(Debug, Clone)]
pub struct BlockStreamConfig {
    /// 无进展多久后按块重传
    pub retransmit: Duration,
}

impl Default for BlockStreamConfig {
    fn default() -> Self {
        Self { retransmit: RETRANSMIT_DEFAULT }
    }
}

/// 路径规范化（续传键第二段；FS-001 路径越界）：
/// 拒绝 `..` 分段穿越，折叠空段与 `.`；返回非空规范化相对路径（`/` 分隔）。
pub fn normalize_path(raw: &str) -> Result<String, FabricError> {
    let mut segs: Vec<&str> = Vec::new();
    for seg in raw.split(['/', '\\']) {
        match seg {
            "" | "." => {}
            ".." => return Err(FabricError::Fs("FS-001 路径越界（.. 穿越拒绝）".into())),
            s => segs.push(s),
        }
    }
    if segs.is_empty() {
        return Err(FabricError::Fs("FS-001 路径越界（空路径）".into()));
    }
    Ok(segs.join("/"))
}

/// 断点续传键（PSR-S3-04 定稿）：`(job-id, 规范化路径)`；块序号由存储按高水位承载。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ResumeKey {
    pub job_id: String,
    pub path: String,
}

impl ResumeKey {
    /// job-id 必须由上层生成且非空；路径经 [`normalize_path`] 规范化（FS-001）
    pub fn new(job_id: impl Into<String>, raw_path: &str) -> Result<Self, FabricError> {
        let job_id = job_id.into();
        if job_id.is_empty() {
            return Err(FabricError::Fs("FS-001 job-id 为空（续传键须由上层生成）".into()));
        }
        Ok(Self { job_id, path: normalize_path(raw_path)? })
    }
}

/// 断点续传持久化接口（PF 6.7：未完成状态由上层持久化，基座只提供键与机制）。
pub trait ResumeStore: Send + Sync {
    /// 已连续校验通过的块数（高水位）；None = 无未完成记录
    fn watermark(&self, key: &ResumeKey) -> Option<u32>;
    /// 推进高水位（每通过校验一块调用）
    fn set_watermark(&self, key: &ResumeKey, blocks: u32);
    /// 传输完成后清除
    fn clear(&self, key: &ResumeKey);
}

/// 内存实现（测试与嵌入示例；上层持久化用文件/DB 自行实现）
#[derive(Default)]
pub struct InMemoryResumeStore(std::sync::Mutex<std::collections::HashMap<ResumeKey, u32>>);

impl ResumeStore for InMemoryResumeStore {
    fn watermark(&self, key: &ResumeKey) -> Option<u32> {
        self.0.lock().expect("poisoned").get(key).copied()
    }
    fn set_watermark(&self, key: &ResumeKey, blocks: u32) {
        self.0.lock().expect("poisoned").insert(key.clone(), blocks);
    }
    fn clear(&self, key: &ResumeKey) {
        self.0.lock().expect("poisoned").remove(key);
    }
}

/// BEGIN 信封（META 帧承载；PSR-S3-04：job-id 由上层生成、跨重连稳定）
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Begin {
    pub op: String,
    pub job_id: String,
    /// 规范化路径（经 [`normalize_path`]）
    pub path: String,
    pub total_len: u64,
}

impl Begin {
    pub fn new(key: &ResumeKey, total_len: u64) -> Self {
        Self {
            op: "fs-begin".into(),
            job_id: key.job_id.clone(),
            path: key.path.clone(),
            total_len,
        }
    }

    pub fn encode(&self) -> Result<Frame, FabricError> {
        let bytes = serde_json::to_vec(self).map_err(|e| FabricError::Config(e.to_string()))?;
        Ok(Frame::new(FrameKind::Meta, 0, bytes)?)
    }

    pub fn parse(payload: &[u8]) -> Result<Self, FabricError> {
        let b: Self = serde_json::from_slice(payload)
            .map_err(|e| FabricError::ProtocolViolation(format!("BEGIN 信封非法: {e}")))?;
        // op 必须为 fs-begin（BEGIN 报文标识；防其他 META 信封误入块流）
        if b.op != "fs-begin" {
            return Err(FabricError::Fs(format!("FS-001 BEGIN op 非法: {}", b.op)));
        }
        // path 必须已过 normalize_path（重校验幂等：拒绝 .. 穿越与空路径，FS-001）
        normalize_path(&b.path)?;
        // job-id 须由上层生成且非空（续传键第一段）
        if b.job_id.is_empty() {
            return Err(FabricError::Fs("FS-001 job-id 为空（续传键须由上层生成）".into()));
        }
        // total_len 合理上限（防恶意超大声明）
        if b.total_len > MAX_TOTAL_LEN {
            return Err(FabricError::Fs(format!(
                "FS-001 total_len 超上限（{} > {MAX_TOTAL_LEN}）",
                b.total_len
            )));
        }
        Ok(b)
    }
}

// ---------- 线上编解码 ----------

/// 块 DATA 帧：`[0x01][seq u32 LE][sha256 32B][data]`
pub fn encode_block(seq: u32, sha: &[u8; 32], data: &[u8]) -> Result<Frame, FabricError> {
    Ok(Frame::data(encode_block_payload(seq, sha, data))?)
}

fn encode_block_payload(seq: u32, sha: &[u8; 32], data: &[u8]) -> Vec<u8> {
    let mut payload = Vec::with_capacity(1 + 4 + 32 + data.len());
    payload.push(MSG_BLK);
    payload.extend_from_slice(&seq.to_le_bytes());
    payload.extend_from_slice(sha);
    payload.extend_from_slice(data);
    payload
}

fn decode_block(payload: &[u8]) -> Result<(u32, [u8; 32], &[u8]), FabricError> {
    if payload.first() != Some(&MSG_BLK) || payload.len() < 1 + 4 + 32 {
        return Err(FabricError::ProtocolViolation("块流 DATA 帧格式非法".into()));
    }
    let seq = u32::from_le_bytes(payload[1..5].try_into().expect("len checked"));
    let sha: [u8; 32] = payload[5..37].try_into().expect("len checked");
    Ok((seq, sha, &payload[37..]))
}

/// ACK 帧：`[watermark u32 LE]`（累计已校验块数）
pub fn encode_ack(watermark: u32) -> Result<Frame, FabricError> {
    Ok(Frame::new(FrameKind::Ack, 0, watermark.to_le_bytes().to_vec())?)
}

fn decode_ack(frame: &Frame) -> Result<u32, FabricError> {
    if frame.kind != FrameKind::Ack || frame.payload.len() != 4 {
        return Err(FabricError::ProtocolViolation("块流 ACK 帧格式非法".into()));
    }
    Ok(u32::from_le_bytes(frame.payload[..4].try_into().expect("len checked")))
}

// ---------- 内部工具 ----------

/// 总块数（向上取整）。块数超 u32 上限按 FS-001 拒绝——禁用 `as u32` 强转
/// （如 2^56 块会被截为 0，导致接收端把续传水位误判为越界而清空续传集合）
fn total_blocks(total_len: u64) -> Result<u32, FabricError> {
    let blocks = total_len.div_ceil(BLOCK_SIZE as u64);
    u32::try_from(blocks)
        .map_err(|_| FabricError::Fs(format!("FS-001 total_len 过大（块数 {blocks} 超 u32 上限）")))
}

/// 第 seq 块的期望字节数（末块可为部分块）
fn block_len(seq: u32, total_len: u64) -> usize {
    let start = seq as u64 * BLOCK_SIZE as u64;
    (total_len.saturating_sub(start).min(BLOCK_SIZE as u64)) as usize
}

/// 读下一帧（带可选中止信号）
async fn next_frame<S>(reader: &mut S, abort: &Option<Arc<Notify>>) -> Result<Frame, FabricError>
where
    S: futures::Stream<Item = Result<Frame, crate::frame::FrameError>> + Unpin,
{
    tokio::select! {
        _ = async {
            match abort {
                Some(a) => a.notified().await,
                None => std::future::pending::<()>().await,
            }
        } => Err(FabricError::Handshake("块流会话被中止".into())),
        item = reader.next() => match item {
            Some(Ok(f)) => Ok(f),
            Some(Err(e)) => Err(e.into()),
            None => Err(FabricError::Handshake("块流对端已关闭".into())),
        },
    }
}

// ---------- 发送端 ----------

/// 块流发送端（PF 6.7）：BEGIN(META) → 首答 ACK 高水位（续传起点，源跳过对应前缀）→
/// 块(DATA，在途 ≤ ACK_WINDOW) → 累计 ACK；无进展超时按块重传。
/// src 须为"发送起点"字节源：续传时基座顺序读丢弃已持久化前缀（上层也可直接传已 seek 的源）。
pub async fn send_file<S>(
    io: SessionIo,
    mut src: S,
    begin: Begin,
    cfg: BlockStreamConfig,
    stats: Arc<crate::converter::SessionStats>,
    abort: Option<Arc<Notify>>,
) -> Result<(), FabricError>
where
    S: AsyncRead + Unpin + Send,
{
    let SessionIo { mut reader, mut writer } = io;
    let total = total_blocks(begin.total_len)?;

    // BEGIN
    writer.send(begin.encode()?).await?;

    // 续传握手：等待首答 ACK(w)（w = 续传起点），握手前不发任何块
    let mut last_progress = Instant::now();
    let mut buf = vec![0u8; BLOCK_SIZE];
    let mut acked: u32 = loop {
        tokio::select! {
            _ = async {
                match &abort {
                    Some(a) => a.notified().await,
                    None => std::future::pending::<()>().await,
                }
            } => return Ok(()),
            item = reader.next() => {
                let frame = match item {
                    Some(Ok(f)) => f,
                    Some(Err(e)) => return Err(e.into()),
                    None => return Err(FabricError::Handshake("块流对端已关闭".into())),
                };
                match frame.kind {
                    FrameKind::Ack => {
                        let w = decode_ack(&frame)?;
                        // 防御：续传水位不得超总块数（恶意 ACK 会造成 src 越界跳读）
                        if w > total {
                            return Err(FabricError::ProtocolViolation(
                                "块流续传 ACK 水位超总块数".into(),
                            ));
                        }
                        // 跳过对端已持久化前缀（顺序读丢弃；上层也可直接传已 seek 的源）
                        let mut left = w as u64 * BLOCK_SIZE as u64;
                        while left > 0 {
                            let want = (left.min(BLOCK_SIZE as u64)) as usize;
                            src.read_exact(&mut buf[..want]).await?;
                            left -= want as u64;
                        }
                        break w;
                    }
                    FrameKind::Close => return Ok(()),
                    _ => {}
                }
            }
        }
    };
    let mut next: u32 = acked;
    let mut inflight: VecDeque<(u32, Vec<u8>)> = VecDeque::new(); // (seq, DATA payload)
    let mut filled: usize = 0; // 当前块已读前缀（跨 select! 迭代累积，凑满整块即清零）
    let mut ticker = tokio::time::interval(cfg.retransmit);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ticker.tick().await; // interval 首次 tick 立即完成，跳过

    loop {
        tokio::select! {
            _ = async {
                match &abort {
                    Some(a) => a.notified().await,
                    None => std::future::pending::<()>().await,
                }
            } => return Ok(()),
            item = reader.next() => {
                let frame = match item {
                    Some(Ok(f)) => f,
                    Some(Err(e)) => return Err(e.into()),
                    None => return Err(FabricError::Handshake("块流对端已关闭".into())),
                };
                match frame.kind {
                    FrameKind::Ack => {
                        let w = decode_ack(&frame)?;
                        // 防御：水位不得超发送进度（恶意超前 ACK 会使 next-acked u32 下溢）
                        if w > next {
                            return Err(FabricError::ProtocolViolation(
                                "块流 ACK 水位超发送进度".into(),
                            ));
                        }
                        if w > acked {
                            acked = w;
                            last_progress = Instant::now();
                            while inflight.front().map(|(s, _)| *s < w).unwrap_or(false) {
                                inflight.pop_front();
                            }
                        }
                    }
                    FrameKind::Close => return Ok(()),
                    _ => {}
                }
            }
            _ = ticker.tick() => {
                // 无进展超时：按块重传在途块（窗口 ≤4，代价有界）
                if !inflight.is_empty() && last_progress.elapsed() >= cfg.retransmit {
                    for (_, payload) in inflight.iter() {
                        writer.send(Frame::data(payload.clone())?).await?;
                    }
                }
            }
            // 块读取（取消安全）：read 单次 poll，Ready(Ok(n)) 数据在返回值中、
            // Pending 被取消无损失；跨迭代以 filled 前缀累积，凑满整块才编码发送。
            // 此处禁用 read_exact——select! 中被取消会丢弃已读 partial（pipe 游标
            // 已前移）且其 Err（EOF）被 `_` 吞掉，分支体将用 buf 残留数据发块。
            n = src.read(&mut buf[filled..block_len(next, begin.total_len)]),
                if next < total && next - acked < ACK_WINDOW => {
                let want = block_len(next, begin.total_len);
                match n {
                    // src 提前 EOF：块数据不足（上层须从 0 喂满 total_len）
                    Ok(0) => {
                        return Err(FabricError::Fs(format!(
                            "文件源提前结束（块 {next} 需 {want} 字节，仅读到 {filled}）"
                        )));
                    }
                    Ok(n) => {
                        filled += n;
                        if filled == want {
                            let sha: [u8; 32] = Sha256::digest(&buf[..want]).into();
                            let payload = encode_block_payload(next, &sha, &buf[..want]);
                            writer.send(Frame::data(payload.clone())?).await?;
                            stats.add_tx(want as u64);
                            inflight.push_back((next, payload));
                            next += 1;
                            filled = 0;
                        }
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        }
        // 全部确认即结束（接收端随后 CLOSE；本端收到 ACK(total) 即退出）
        if acked == total {
            let _ = writer.flush().await;
            return Ok(());
        }
    }
}

// ---------- 接收端 ----------

/// 块流接收端（PF 6.7）：BEGIN → 首答 ACK(高水位)（续传起点）→ 逐块校验
/// （FS-002 校验失败 / FS-003 块序号非法）→ 写 sink → 累计 ACK → 完成后 CLOSE。
/// sink 须由上层定位到高水位对应偏移（基座只顺序写新块）；返回 (BEGIN, sink) 供上层登记与续写。
pub async fn recv_file<W>(
    io: SessionIo,
    mut sink: W,
    store: Arc<dyn ResumeStore>,
    stats: Arc<crate::converter::SessionStats>,
    abort: Option<Arc<Notify>>,
) -> Result<(Begin, W), FabricError>
where
    W: AsyncWrite + Unpin + Send,
{
    let SessionIo { mut reader, mut writer } = io;

    // 1. BEGIN（META 帧）
    let begin = loop {
        let f = next_frame(&mut reader, &abort).await?;
        match f.kind {
            FrameKind::Meta => break Begin::parse(&f.payload)?,
            FrameKind::Close => {
                return Err(FabricError::Handshake("发送端在 BEGIN 前关闭".into()))
            }
            _ => {}
        }
    };
    let key = ResumeKey { job_id: begin.job_id.clone(), path: begin.path.clone() };
    let total = total_blocks(begin.total_len)?;

    // 2. 续传高水位（记录矛盾或超界按全新处理）
    let mut expected = store.watermark(&key).unwrap_or(0);
    if expected > total {
        store.clear(&key);
        expected = 0;
    }
    writer.send(encode_ack(expected)?).await?;

    if total == 0 {
        sink.flush().await?;
        store.clear(&key);
        let _ = writer.send(Frame::close("fs complete")?).await;
        return Ok((begin, sink));
    }

    // 3. 逐块接收与校验
    loop {
        let f = next_frame(&mut reader, &abort).await?;
        match f.kind {
            FrameKind::Data => {
                let (seq, sha, data) = decode_block(&f.payload)?;
                if seq > expected {
                    return Err(FabricError::Fs(format!(
                        "FS-003 块序号非法: {seq} > 期望 {expected}"
                    )));
                }
                if seq < expected {
                    // 重传重复块：已校验持久化，忽略并回当前高水位
                    writer.send(encode_ack(expected)?).await?;
                    continue;
                }
                let want = block_len(seq, begin.total_len);
                if data.len() != want {
                    return Err(FabricError::ProtocolViolation(format!(
                        "块 {seq} 长度 {} 与序号不符（应为 {want}）",
                        data.len()
                    )));
                }
                let digest: [u8; 32] = Sha256::digest(data).into();
                if digest != sha {
                    return Err(FabricError::Fs(format!("FS-002 块 {seq} 校验失败")));
                }
                sink.write_all(data).await?;
                expected += 1;
                store.set_watermark(&key, expected);
                stats.add_rx(data.len() as u64);
                writer.send(encode_ack(expected)?).await?;
                if expected == total {
                    sink.flush().await?;
                    store.clear(&key);
                    let _ = writer.send(Frame::close("fs complete")?).await;
                    return Ok((begin, sink));
                }
            }
            FrameKind::Close => {
                return Err(FabricError::Handshake("块流对端中途关闭".into()))
            }
            FrameKind::Meta | FrameKind::Ping | FrameKind::Ack => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::converter::SessionStats;
    use std::io::Cursor;
    use std::pin::Pin;
    use std::task::{Context, Poll};
    use tokio::io::duplex;
    use tokio::time::timeout;

    /// 确定性伪随机样本
    fn sample(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8).collect()
    }

    /// 永不就绪的源（poll_read 恒 Pending）：供"恶意超进度 ACK"测试消除
    /// tokio::select! 竞态——源挂起后发块分支不再执行，恶意 ACK 必在 next=0 时被处理
    struct PendingSrc;
    impl AsyncRead for PendingSrc {
        fn poll_read(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            _buf: &mut tokio::io::ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            Poll::Pending
        }
    }

    fn cfg(retransmit_ms: u64) -> BlockStreamConfig {
        BlockStreamConfig { retransmit: Duration::from_millis(retransmit_ms) }
    }

    /// FS-001：路径越界与规范化
    #[test]
    fn fs001_path_normalize() {
        assert!(matches!(normalize_path("../../etc/passwd"), Err(FabricError::Fs(m)) if m.contains("FS-001")));
        assert!(matches!(normalize_path("a/..\\b"), Err(FabricError::Fs(m)) if m.contains("FS-001")));
        assert!(matches!(normalize_path("./"), Err(FabricError::Fs(m)) if m.contains("FS-001")));
        assert_eq!(normalize_path("docs/./report//final.bin").unwrap(), "docs/report/final.bin");
        assert_eq!(normalize_path("a/b.txt").unwrap(), "a/b.txt");
        assert!(matches!(ResumeKey::new("", "x"), Err(FabricError::Fs(m)) if m.contains("FS-001")));
    }

    /// BEGIN 守卫回归（评审⑤⑥）：op 非法 / path 未规范化 / job_id 为空 / total_len 超上限
    /// 一律按 FS-001 拒绝
    #[test]
    fn begin_parse_guards_fs001() {
        let ok = Begin {
            op: "fs-begin".into(),
            job_id: "j".into(),
            path: "a/b.bin".into(),
            total_len: 1024,
        };
        assert!(Begin::parse(&serde_json::to_vec(&ok).unwrap()).is_ok());

        let bad_op = Begin { op: "other-op".into(), ..ok.clone() };
        assert!(matches!(Begin::parse(&serde_json::to_vec(&bad_op).unwrap()),
            Err(FabricError::Fs(m)) if m.contains("FS-001")));

        let bad_path = Begin { path: "../etc".into(), ..ok.clone() };
        assert!(matches!(Begin::parse(&serde_json::to_vec(&bad_path).unwrap()),
            Err(FabricError::Fs(m)) if m.contains("FS-001")));

        let empty_job = Begin { job_id: "".into(), ..ok.clone() };
        assert!(matches!(Begin::parse(&serde_json::to_vec(&empty_job).unwrap()),
            Err(FabricError::Fs(m)) if m.contains("FS-001")));

        let huge_len = Begin { total_len: MAX_TOTAL_LEN + 1, ..ok.clone() };
        assert!(matches!(Begin::parse(&serde_json::to_vec(&huge_len).unwrap()),
            Err(FabricError::Fs(m)) if m.contains("FS-001")));
    }

    /// total_blocks 强转截断回归（评审⑤）：块数超 u32 用 try_from 拒绝（FS-001），
    /// 不再静默截断（如 2^32 块截为 0 会清空续传集合）
    #[test]
    fn total_blocks_rejects_u32_overflow() {
        assert_eq!(total_blocks(0).unwrap(), 0);
        assert_eq!(total_blocks(BLOCK_SIZE as u64 - 1).unwrap(), 1);
        // 块数 2^32 超 u32 上限 → FS-001 拒绝
        let huge = (u32::MAX as u64 + 1) * BLOCK_SIZE as u64;
        assert!(matches!(total_blocks(huge), Err(FabricError::Fs(m)) if m.contains("FS-001")));
    }

    /// 恶意超大 BEGIN 回归（评审⑤）：total_len 超上限的 BEGIN 在接收端按 FS-001 拒绝，
    /// 且不清空既有续传水位（强转截断为 0 时的旧缺陷会把续传集合清掉）
    #[tokio::test]
    async fn begin_total_len_over_limit_rejected_fs001() {
        let key = ResumeKey::new("job-huge", "a.bin").unwrap();
        let store = Arc::new(InMemoryResumeStore::default());
        store.set_watermark(&key, 3); // 既有未完成水位
        let (a, b) = duplex(4096);
        let mut sio = SessionIo::new(Box::new(a));
        let recv = tokio::spawn(recv_file(
            SessionIo::new(Box::new(b)),
            Vec::new(),
            store.clone(),
            Arc::new(SessionStats::default()),
            None,
        ));
        let huge = Begin {
            op: "fs-begin".into(),
            job_id: key.job_id.clone(),
            path: key.path.clone(),
            total_len: MAX_TOTAL_LEN + 1,
        };
        sio.writer.send(huge.encode().unwrap()).await.unwrap();
        let err = recv.await.unwrap().unwrap_err();
        assert!(err.to_string().contains("FS-001"), "实际: {err}");
        assert_eq!(store.watermark(&key), Some(3), "恶意 BEGIN 不得清空既有续传水位");
    }

    /// 正常传输（3 块含部分末块）：内容一致、逐块校验通过、完成即清键
    #[tokio::test]
    async fn roundtrip_three_blocks() {
        let source = sample(BLOCK_SIZE * 2 + 1024);
        let key = ResumeKey::new("job-rt", "dir/file.bin").unwrap();
        let store = Arc::new(InMemoryResumeStore::default());
        let cfg = BlockStreamConfig::default();
        let (a, b) = duplex(2 << 20);
        let begin = Begin::new(&key, source.len() as u64);

        let sender = tokio::spawn(send_file(
            SessionIo::new(Box::new(a)),
            Cursor::new(source.clone()),
            begin,
            cfg.clone(),
            Arc::new(SessionStats::default()),
            None,
        ));
        let recv_stats = Arc::new(SessionStats::default());
        let (got, sink) = recv_file(
            SessionIo::new(Box::new(b)),
            Vec::new(),
            store.clone(),
            recv_stats.clone(),
            None,
        )
        .await
        .unwrap();
        sender.await.unwrap().unwrap();

        assert_eq!(got.path, "dir/file.bin");
        assert_eq!(sink, source);
        assert_eq!(recv_stats.snapshot().1, source.len() as u64);
        assert!(store.watermark(&key).is_none(), "完成即清除续传键");
    }

    /// 恶意 ACK 防御（P1-2 回归）：握手水位超总块数 → 协议违规拒绝（防 src 越界跳读）
    #[tokio::test]
    async fn malicious_ack_over_total_rejected() {
        let source = sample(BLOCK_SIZE * 2);
        let key = ResumeKey::new("job-ack1", "dir/file.bin").unwrap();
        let (a, b) = duplex(2 << 20);
        let sender = tokio::spawn(send_file(
            SessionIo::new(Box::new(a)),
            Cursor::new(source.clone()),
            Begin::new(&key, source.len() as u64),
            BlockStreamConfig::default(),
            Arc::new(SessionStats::default()),
            None,
        ));
        let mut rio = SessionIo::new(Box::new(b));
        let bf = rio.reader.next().await.unwrap().unwrap();
        assert_eq!(bf.kind, FrameKind::Meta); // BEGIN
        // 恶意 ACK(total+1)：2 块文件却 ACK 3
        rio.writer.send(encode_ack(3).unwrap()).await.unwrap();
        let err = sender.await.unwrap().unwrap_err();
        assert!(matches!(err, FabricError::ProtocolViolation(m) if m.contains("ACK 水位超总块数")));
    }

    /// 恶意 ACK 防御（P1-2 回归）：主循环水位超发送进度 → 协议违规拒绝
    /// （否则 next-acked u32 下溢：debug panic / release 回绕卡死重传判定）
    /// 源用 PendingSrc 挂起发块分支，确保 ACK(2) 一定在发送进度推进前被读取
    #[tokio::test]
    async fn malicious_ack_over_progress_rejected() {
        let source = sample(BLOCK_SIZE * 2);
        let key = ResumeKey::new("job-ack2", "dir/file.bin").unwrap();
        let (a, b) = duplex(2 << 20);
        let sender = tokio::spawn(send_file(
            SessionIo::new(Box::new(a)),
            PendingSrc,
            Begin::new(&key, source.len() as u64),
            BlockStreamConfig::default(),
            Arc::new(SessionStats::default()),
            None,
        ));
        let mut rio = SessionIo::new(Box::new(b));
        let bf = rio.reader.next().await.unwrap().unwrap();
        assert_eq!(bf.kind, FrameKind::Meta);
        rio.writer.send(encode_ack(0).unwrap()).await.unwrap(); // 合法握手 ACK(0)
        // 恶意 ACK(2)：未收任何块却超前 ACK 2 块（> 发送进度 next）
        rio.writer.send(encode_ack(2).unwrap()).await.unwrap();
        let err = sender.await.unwrap().unwrap_err();
        assert!(matches!(err, FabricError::ProtocolViolation(m) if m.contains("ACK 水位超发送进度")));
    }

    /// AC-M3-03 断点续传：中断后以同 job-id/路径重建会话，从高水位续传成功
    #[tokio::test]
    async fn resume_after_break() {
        let source = sample(BLOCK_SIZE * 2 + 1024);
        let key = ResumeKey::new("job-1", "docs/./report.bin").unwrap();
        assert_eq!(key.path, "docs/report.bin");
        let store = Arc::new(InMemoryResumeStore::default());
        let cfg = BlockStreamConfig::default();

        // 阶段一：手动驱动接收端——收 BEGIN、收块 0、校验并持久化，随后连接中断
        let (a, b) = duplex(2 << 20);
        let mut sio = SessionIo::new(Box::new(a));
        sio.writer.send(Begin::new(&key, source.len() as u64).encode().unwrap()).await.unwrap();
        let mut rio = SessionIo::new(Box::new(b));
        let bf = rio.reader.next().await.unwrap().unwrap();
        assert_eq!(bf.kind, FrameKind::Meta);
        rio.writer.send(encode_ack(0).unwrap()).await.unwrap();
        let d0 = &source[..BLOCK_SIZE];
        let sha0: [u8; 32] = Sha256::digest(d0).into();
        sio.writer.send(encode_block(0, &sha0, d0).unwrap()).await.unwrap();
        let blk = rio.reader.next().await.unwrap().unwrap();
        let (seq, sha, data) = decode_block(&blk.payload).unwrap();
        assert_eq!(seq, 0);
        assert_eq!(Sha256::digest(data).as_slice(), &sha);
        store.set_watermark(&key, 1); // 上层持久化未完成状态
        rio.writer.send(encode_ack(1).unwrap()).await.unwrap();
        drop(rio); // 连接中断
        drop(sio);

        // 阶段二：重建连接续传——sink 由上层定位到高水位偏移（前缀已持久化）
        let sink = source[..BLOCK_SIZE].to_vec();
        let (a2, b2) = duplex(2 << 20);
        let sender = tokio::spawn(send_file(
            SessionIo::new(Box::new(a2)),
            Cursor::new(source.clone()),
            Begin::new(&key, source.len() as u64),
            cfg.clone(),
            Arc::new(SessionStats::default()),
            None,
        ));
        let (got, sink) = recv_file(
            SessionIo::new(Box::new(b2)),
            sink,
            store.clone(),
            Arc::new(SessionStats::default()),
            None,
        )
        .await
        .unwrap();
        sender.await.unwrap().unwrap();

        assert_eq!(got.job_id, "job-1");
        assert_eq!(sink, source, "中断后续传成功，逐块校验一致（AC-M3-03）");
        assert!(store.watermark(&key).is_none());
    }

    /// FS-002：块校验失败
    #[tokio::test]
    async fn checksum_failure_fs002() {
        let source = sample(BLOCK_SIZE);
        let key = ResumeKey::new("job-2", "a.bin").unwrap();
        let store = Arc::new(InMemoryResumeStore::default());
        let (a, b) = duplex(1 << 20);
        let mut sio = SessionIo::new(Box::new(a));
        let recv = tokio::spawn(recv_file(
            SessionIo::new(Box::new(b)),
            Vec::new(),
            store.clone(),
            Arc::new(SessionStats::default()),
            None,
        ));
        sio.writer.send(Begin::new(&key, source.len() as u64).encode().unwrap()).await.unwrap();
        let bad: [u8; 32] = Sha256::digest(b"corrupt").into();
        sio.writer.send(encode_block(0, &bad, &source).unwrap()).await.unwrap();
        let err = recv.await.unwrap().unwrap_err();
        assert!(err.to_string().contains("FS-002"), "实际: {err}");
    }

    /// FS-003：块序号非法（乱序首块）
    #[tokio::test]
    async fn out_of_order_fs003() {
        let source = sample(4096);
        let key = ResumeKey::new("job-3", "a.bin").unwrap();
        let store = Arc::new(InMemoryResumeStore::default());
        let (a, b) = duplex(1 << 20);
        let mut sio = SessionIo::new(Box::new(a));
        let recv = tokio::spawn(recv_file(
            SessionIo::new(Box::new(b)),
            Vec::new(),
            store.clone(),
            Arc::new(SessionStats::default()),
            None,
        ));
        sio.writer.send(Begin::new(&key, source.len() as u64).encode().unwrap()).await.unwrap();
        let sha: [u8; 32] = Sha256::digest(&source).into();
        sio.writer.send(encode_block(3, &sha, &source).unwrap()).await.unwrap();
        let err = recv.await.unwrap().unwrap_err();
        assert!(err.to_string().contains("FS-003"), "实际: {err}");
    }

    /// ACK 窗口 4：发送端在途块不超过 4（PF 6.7）
    #[tokio::test]
    async fn ack_window_bounds_inflight() {
        let source = sample(BLOCK_SIZE * 6);
        let key = ResumeKey::new("job-w", "w.bin").unwrap();
        let cfg = BlockStreamConfig::default();
        let (a, b) = duplex(2 << 20);
        let begin = Begin::new(&key, source.len() as u64);
        let sender = tokio::spawn(send_file(
            SessionIo::new(Box::new(a)),
            Cursor::new(source),
            begin,
            cfg.clone(),
            Arc::new(SessionStats::default()),
            None,
        ));
        let mut rio = SessionIo::new(Box::new(b));
        let bf = timeout(Duration::from_secs(2), rio.reader.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(bf.kind, FrameKind::Meta);
        rio.writer.send(encode_ack(0).unwrap()).await.unwrap();

        let mut seqs = Vec::new();
        for _ in 0..4 {
            let f = timeout(Duration::from_secs(2), rio.reader.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let (s, _, _) = decode_block(&f.payload).unwrap();
            seqs.push(s);
        }
        assert_eq!(seqs, vec![0, 1, 2, 3]);
        // 窗口封顶：150ms 内无新块
        assert!(
            timeout(Duration::from_millis(150), rio.reader.next()).await.is_err(),
            "在途块已达窗口上限，不应继续发送"
        );
        rio.writer.send(encode_ack(4).unwrap()).await.unwrap();
        for expect in [4u32, 5] {
            let f = timeout(Duration::from_secs(2), rio.reader.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let (s, _, _) = decode_block(&f.payload).unwrap();
            assert_eq!(s, expect);
        }
        rio.writer.send(encode_ack(6).unwrap()).await.unwrap();
        sender.await.unwrap().unwrap();
    }

    /// 无进展超时触发发送端按块重传；接收端对重复块容错（PF 6.7 发送端按块重传）
    #[tokio::test]
    async fn retransmits_on_no_progress() {
        let source = sample(BLOCK_SIZE + 10); // 2 块（256 KiB + 10 B）
        let key = ResumeKey::new("job-x", "x.bin").unwrap();
        let cfg = cfg(100); // 缩短重传间隔以加速用例
        let (a, b) = duplex(2 << 20);
        let sender = tokio::spawn(send_file(
            SessionIo::new(Box::new(a)),
            Cursor::new(source.clone()),
            Begin::new(&key, source.len() as u64),
            cfg.clone(),
            Arc::new(SessionStats::default()),
            None,
        ));
        let mut rio = SessionIo::new(Box::new(b));
        let bf = timeout(Duration::from_secs(2), rio.reader.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(bf.kind, FrameKind::Meta);
        rio.writer.send(encode_ack(0).unwrap()).await.unwrap();

        // 窗口开放：块 0、1 依次在途（在途 ≤4）
        let mut seen = Vec::new();
        for _ in 0..2 {
            let f = timeout(Duration::from_secs(2), rio.reader.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            assert_eq!(f.kind, FrameKind::Data);
            let (seq, _, _) = decode_block(&f.payload).unwrap();
            seen.push(seq);
        }
        seen.sort_unstable();
        assert_eq!(seen, vec![0, 1]);

        // 收块后故意不回 ACK，制造无进展窗口 → 观察重传副本
        let mut resent = Vec::new();
        for _ in 0..2 {
            let f = timeout(Duration::from_secs(2), rio.reader.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            assert_eq!(f.kind, FrameKind::Data);
            let (seq, _, _) = decode_block(&f.payload).unwrap();
            resent.push(seq);
        }
        resent.sort_unstable();
        assert_eq!(resent, vec![0, 1], "无进展超时触发按块重传");

        rio.writer.send(encode_ack(2).unwrap()).await.unwrap();
        sender.await.unwrap().unwrap();
    }

    /// 空文件：0 块直接完成
    #[tokio::test]
    async fn empty_file_completes() {
        let key = ResumeKey::new("job-e", "empty.bin").unwrap();
        let store = Arc::new(InMemoryResumeStore::default());
        let cfg = BlockStreamConfig::default();
        let (a, b) = duplex(4096);
        let sender = tokio::spawn(send_file(
            SessionIo::new(Box::new(a)),
            Cursor::new(Vec::new()),
            Begin::new(&key, 0),
            cfg.clone(),
            Arc::new(SessionStats::default()),
            None,
        ));
        let (_, sink) = recv_file(
            SessionIo::new(Box::new(b)),
            Vec::new(),
            store.clone(),
            Arc::new(SessionStats::default()),
            None,
        )
        .await
        .unwrap();
        sender.await.unwrap().unwrap();
        assert!(sink.is_empty());
        assert!(store.watermark(&key).is_none());
    }
}
