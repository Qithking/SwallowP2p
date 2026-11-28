//! 逐流背压（FR-SESS-03）：写侧每子流 1 MiB 有界通道；读侧 governor 令牌桶（速率与突发 = 2×速率×0.1s）。
//! 限速参数由上层按能力约束注入（基座不感知"为什么限速"，只承载机制）。

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::{mpsc, OwnedSemaphorePermit, Semaphore};

use crate::frame::Frame;

/// 写侧有界通道默认容量（1 MiB，按 payload 字节计）
pub const WRITE_CHANNEL_BYTES: usize = 1024 * 1024;
const MAX_PENDING_FRAMES: usize = 64;

/// 读侧 governor：令牌桶限速。突发 = 2 × 速率 × 0.1s（PF 5.2）。
#[derive(Debug)]
pub struct TokenBucket {
    rate_bps: u64,
    burst: u64,
    tokens: f64,
    last_refill: Instant,
}

impl TokenBucket {
    pub fn new(rate_bps: u64) -> Self {
        let rate = rate_bps.max(1);
        let burst = (rate as f64 * 0.2).ceil() as u64; // 2 × rate × 0.1s
        Self {
            rate_bps: rate,
            burst,
            tokens: burst as f64,
            last_refill: Instant::now(),
        }
    }

    pub fn rate_bps(&self) -> u64 {
        self.rate_bps
    }

    pub fn burst(&self) -> u64 {
        self.burst
    }

    /// 尝试取 n 字节配额：返回 (实际授予字节数, 建议等待时长)。
    /// 授予可能小于请求（授予 0 时等待时长为补足到至少 1 字节的时间）。
    pub fn take(&mut self, n: usize) -> (usize, Duration) {
        let n = n.max(1);
        let now = Instant::now();
        let dt = now.duration_since(self.last_refill).as_secs_f64();
        self.last_refill = now;
        self.tokens = (self.tokens + dt * self.rate_bps as f64).min(self.burst as f64);

        let avail = self.tokens.floor() as u64;
        if avail >= n as u64 {
            self.tokens -= n as f64;
            (n, Duration::ZERO)
        } else {
            self.tokens -= avail as f64;
            let deficit = (n as u64 - avail).max(1);
            let wait = Duration::from_secs_f64(deficit as f64 / self.rate_bps as f64);
            (avail as usize, wait)
        }
    }
}

type Msg = (Frame, OwnedSemaphorePermit);

/// 写侧：按 payload 字节计量的有界发送端。`send` 在容量不足时等待（背压传导到写侧调用者）。
#[derive(Debug, Clone)]
pub struct FrameTx {
    tx: mpsc::Sender<Msg>,
    sem: Arc<Semaphore>,
}

/// 读侧：消费即释放字节许可（随消息中的 permit 丢弃），写侧随之解除阻塞。
#[derive(Debug)]
pub struct FrameRx {
    rx: mpsc::Receiver<Msg>,
}

/// 建立一条按字节计量的帧通道（写侧 1 MiB 有界通道，FR-SESS-03）
pub fn frame_channel(cap_bytes: usize) -> (FrameTx, FrameRx) {
    let cap = cap_bytes.max(1);
    let (tx, rx) = mpsc::channel::<Msg>(MAX_PENDING_FRAMES);
    let sem = Arc::new(Semaphore::new(cap));
    (
        FrameTx { tx, sem: sem.clone() },
        FrameRx { rx },
    )
}

impl FrameTx {
    pub async fn send(&self, frame: Frame) -> Result<(), mpsc::error::SendError<Frame>> {
        let n = frame.payload.len().max(1) as u32;
        // 单帧 payload ≤ 1 MiB ≤ 容量；许可随消息一起传递，读侧消费后释放
        let permit = self
            .sem
            .clone()
            .acquire_many_owned(n)
            .await
            .map_err(|_| mpsc::error::SendError(frame.clone()))?;
        self.tx
            .send((frame, permit))
            .await
            .map_err(|mpsc::error::SendError((f, _))| mpsc::error::SendError(f))
    }

    pub fn try_send(&self, frame: Frame) -> Result<(), TrySendError> {
        let n = frame.payload.len().max(1) as u32;
        let permit = self
            .sem
            .clone()
            .try_acquire_many_owned(n)
            .map_err(|_| TrySendError::Full)?;
        self.tx
            .try_send((frame, permit))
            .map_err(|e| match e {
                mpsc::error::TrySendError::Full(_) => TrySendError::Full,
                mpsc::error::TrySendError::Closed(_) => TrySendError::Closed,
            })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum TrySendError {
    Full,
    Closed,
}

impl FrameRx {
    /// 收帧；消费即释放许可（背压解除）
    pub async fn recv(&mut self) -> Option<Frame> {
        let (frame, _permit) = self.rx.recv().await?;
        Some(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn backpressure_blocks_then_releases() {
        // 容量 2000 B：两帧 1000 B 后第三帧必须等待读侧释放
        let (tx, mut rx) = frame_channel(2000);
        tx.try_send(Frame::data(vec![0u8; 1000]).unwrap()).unwrap();
        tx.try_send(Frame::data(vec![0u8; 1000]).unwrap()).unwrap();
        assert_eq!(tx.try_send(Frame::data(vec![0u8; 1]).unwrap()), Err(TrySendError::Full));

        let f = rx.recv().await.unwrap();
        assert_eq!(f.payload.len(), 1000);
        // 释放 1000 B 后可再发 1000 B
        tx.try_send(Frame::data(vec![0u8; 1000]).unwrap()).unwrap();
        let f2 = rx.recv().await.unwrap();
        assert_eq!(f2.payload.len(), 1000);
    }

    #[test]
    fn token_bucket_rate_and_burst() {
        // 突发 = 2 × 速率 × 0.1s。速率取 1 KB/s：相邻 take 间流逝 <100ms 时必然
        // 部分授予（1 Mbps 下窗口仅 1µs，并行测试抢核时会因 refill 抖动而 flaky）
        let mut b = TokenBucket::new(1_000);
        assert_eq!(b.burst(), 200);
        let (granted, wait) = b.take(200);
        assert_eq!(granted, 200);
        assert_eq!(wait, Duration::ZERO);
        // 突发耗尽后需等待
        let (g2, wait2) = b.take(100);
        assert!(g2 < 100, "突发耗尽后只能部分授予");
        assert!(wait2 > Duration::ZERO);
    }
}
