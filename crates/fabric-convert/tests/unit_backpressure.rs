//! backpressure 模块公开 API 行为缺口补测：
//! frame_channel(0) 容量下限保护、try_send 在接收端关闭后的 Closed 路径、
//! TokenBucket 的突发全量授予 / 桶空授余量与等待时间 / rate_bps=0 与 take(0) 防护。
//! （Full 阻塞-释放主路径已由 src 内测试覆盖，不重复。）

use fabric_convert::backpressure::{frame_channel, TokenBucket, TrySendError};
use fabric_convert::frame::Frame;
use std::time::Duration;

/// Given cap=0（非法容量）→ When frame_channel → Then 容量按 1 兜底，单帧仍可投递并取出。
#[tokio::test]
async fn zero_capacity_floors_to_one() {
    let (tx, mut rx) = frame_channel(0);
    let f = Frame::data(b"x".to_vec()).unwrap();
    tx.try_send(f.clone()).expect("兜底容量至少 1，首帧应成功");
    assert_eq!(rx.recv().await, Some(f), "recv 应取回原帧");
}

/// Given 接收端已 drop → When try_send → Then 返回 Closed（而不是 Full 或 panic）。
#[tokio::test]
async fn try_send_reports_closed_after_rx_drop() {
    let (tx, rx) = frame_channel(2);
    drop(rx);
    let f = Frame::data(b"x".to_vec()).unwrap();
    assert!(matches!(tx.try_send(f), Err(TrySendError::Closed)));
}

/// Given TokenBucket(rate=1000) → Then 初始突发（rate×20%=200）可一次性全量授予且零等待；
/// 桶空后授予余量（< 请求量）并给出正等待时间。
#[tokio::test]
async fn token_bucket_burst_then_partial_grant() {
    let mut tb = TokenBucket::new(1000);
    // 突发预算全量授予、无需等待
    let (n, wait) = tb.take(200);
    assert_eq!(n, 200);
    assert_eq!(wait, Duration::ZERO);

    // 桶已空（两次 take 间隔极短，补充 < 1 token）：授予余量并返回正等待时长
    let (n, wait) = tb.take(200);
    assert!(n < 200, "桶空时不应超发，实际授予 {n}");
    assert!(wait > Duration::ZERO, "授予不足时应给出等待时间");
}

/// Given 退化输入 → Then 不 panic 且语义保守：rate_bps=0 兜底 max(1) 仍可授予；
/// take(0)（空载荷帧）按 1 字节兜底。
#[tokio::test]
async fn token_bucket_guards_degenerate_inputs() {
    // rate_bps=0 → 内部 rate=max(1)，突发=max(1)，除零不 panic
    let mut tb0 = TokenBucket::new(0);
    let (n, _w) = tb0.take(1);
    assert!(n >= 1, "rate=0 兜底后应至少授予 1，实际 {n}");

    // take(0) 按 1 字节兜底（空载荷帧也应消耗配额，防零字节绕过限速）
    let mut tb1 = TokenBucket::new(1000);
    let (n, w) = tb1.take(0);
    assert!(n >= 1, "take(0) 应按 1 字节兜底，实际 {n}");
    assert_eq!(w, Duration::ZERO, "满桶时零等待");
}
