//! 未认证流量预算（FR-SESS-05）：首次 Gate 放行通过前，累计解码信令 ≤ 64 KiB 或 ≤ 8 帧，
//! 超限直接断连（NET-003）。**预算先于一切策略执行**（资源保护优先于策略，PF 7.2）。

pub const DEFAULT_MAX_BYTES: usize = 64 * 1024;
pub const DEFAULT_MAX_FRAMES: u32 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BudgetVerdict {
    Allowed,
    /// 超限——调用方必须直接断连（NET-003）
    Exceeded,
}

#[derive(Debug, Clone)]
pub struct UnauthBudget {
    pub max_bytes: usize,
    pub max_frames: u32,
}

impl Default for UnauthBudget {
    fn default() -> Self {
        Self {
            max_bytes: DEFAULT_MAX_BYTES,
            max_frames: DEFAULT_MAX_FRAMES,
        }
    }
}

#[derive(Debug, Default)]
pub struct BudgetState {
    used_bytes: usize,
    used_frames: u32,
}

impl BudgetState {
    pub fn new() -> Self {
        Self::default()
    }

    /// 记账一次入站解码（bytes = 累计字节数增量）。返回 Exceeded 即断连。
    pub fn charge(&mut self, budget: &UnauthBudget, bytes: usize) -> BudgetVerdict {
        self.used_bytes = self.used_bytes.saturating_add(bytes);
        self.used_frames = self.used_frames.saturating_add(1);
        if self.used_bytes > budget.max_bytes || self.used_frames > budget.max_frames {
            BudgetVerdict::Exceeded
        } else {
            BudgetVerdict::Allowed
        }
    }

    /// Gate 放行通过后清零——预算只约束"首次放行前"的流量
    pub fn reset_authenticated(&mut self) {
        self.used_bytes = 0;
        self.used_frames = 0;
    }

    pub fn used_bytes(&self) -> usize {
        self.used_bytes
    }

    pub fn used_frames(&self) -> u32 {
        self.used_frames
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn within_budget_allowed() {
        let mut s = BudgetState::new();
        let b = UnauthBudget::default();
        for _ in 0..b.max_frames {
            assert_eq!(s.charge(&b, 1024), BudgetVerdict::Allowed);
        }
    }

    /// AC-M1-02（需求侧语义）：未认证流量洪水超 64 KiB / 8 帧预算 → 超限断连
    #[test]
    fn frame_flood_exceeds() {
        let mut s = BudgetState::new();
        let b = UnauthBudget::default();
        let mut verdict = BudgetVerdict::Allowed;
        for _ in 0..=b.max_frames {
            verdict = s.charge(&b, 16);
        }
        assert_eq!(verdict, BudgetVerdict::Exceeded);
        assert!(s.used_frames() > b.max_frames);
    }

    #[test]
    fn byte_flood_exceeds() {
        let mut s = BudgetState::new();
        let b = UnauthBudget::default();
        assert_eq!(s.charge(&b, b.max_bytes), BudgetVerdict::Allowed);
        assert_eq!(s.charge(&b, 1), BudgetVerdict::Exceeded);
    }

    #[test]
    fn reset_after_authentication() {
        let mut s = BudgetState::new();
        let b = UnauthBudget::default();
        let _ = s.charge(&b, b.max_bytes);
        s.reset_authenticated();
        assert_eq!(s.charge(&b, b.max_bytes), BudgetVerdict::Allowed);
    }
}
