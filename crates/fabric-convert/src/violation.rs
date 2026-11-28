//! 违规治理（FR-SESS-04）：帧解码失败 / 超长 / 非法 kind 计协议违规，累计 3 次断开并计入本地事件流。
//! 上层收到 Violation 事件后自行决定是否拉黑（基座不落审计，只上抛事实，FR-SESS-06）。

pub const MAX_VIOLATIONS: u32 = 3;

#[derive(Debug, Default)]
pub struct ViolationTracker {
    count: u32,
}

impl ViolationTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// 记录一次违规，返回累计次数
    pub fn record(&mut self) -> u32 {
        self.count = self.count.saturating_add(1);
        self.count
    }

    pub fn should_disconnect(&self) -> bool {
        self.count >= MAX_VIOLATIONS
    }

    pub fn count(&self) -> u32 {
        self.count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_strikes_disconnect() {
        let mut t = ViolationTracker::new();
        assert_eq!(t.record(), 1);
        assert!(!t.should_disconnect());
        assert_eq!(t.record(), 2);
        assert!(!t.should_disconnect());
        assert_eq!(t.record(), 3);
        assert!(t.should_disconnect());
    }
}
