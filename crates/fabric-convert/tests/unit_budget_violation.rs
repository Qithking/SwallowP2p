//! budget / violation 模块公开 API 行为缺口补测：
//! 零值预算首次记账即超限、记账 saturating 不溢出不 panic、
//! 违规连续登记超过三振阈值后计数持续递增且断连判定不退化。
//! （帧数洪水路径已由 m1_acceptance 覆盖，此处不重复。）

use fabric_convert::budget::{BudgetState, BudgetVerdict, UnauthBudget};
use fabric_convert::violation::ViolationTracker;

/// Given 零值预算 → When 首次 charge → Then 直接 Exceeded：
/// - max_frames=0：任何记账（哪怕 0 字节，帧数 +1）都超限；
/// - max_bytes=0：0 字节帧不消耗字节预算可放行，1 字节即超限。
#[test]
fn zero_budget_rejects_on_first_charge() {
    let zero_frames = UnauthBudget { max_bytes: usize::MAX, max_frames: 0 };
    let mut st = BudgetState::new();
    assert!(matches!(st.charge(&zero_frames, 0), BudgetVerdict::Exceeded));

    let zero_bytes = UnauthBudget { max_bytes: 0, max_frames: u32::MAX };
    let mut st = BudgetState::new();
    assert!(matches!(st.charge(&zero_bytes, 0), BudgetVerdict::Allowed));
    assert!(matches!(st.charge(&zero_bytes, 1), BudgetVerdict::Exceeded));
}

/// Given 巨大字节数反复记账 → Then saturating 加法不 panic、不回绕，始终判超限。
#[test]
fn budget_saturates_without_panic() {
    let budget = UnauthBudget::default();
    let mut st = BudgetState::new();
    // usize::MAX 反复记账：饱和后不再增长，不得溢出回绕导致误判 Allowed
    for _ in 0..4 {
        if st.charge(&budget, usize::MAX) == BudgetVerdict::Exceeded {
            break;
        }
    }
    assert!(matches!(st.charge(&budget, 1), BudgetVerdict::Exceeded));
}

/// Given 违规追踪器 → When 登记违规 4 次（超过 MAX_VIOLATIONS=3）→ Then record 返回值
/// 持续递增到 4，且 should_disconnect 保持 true（断连未实际执行时语义不退化）。
#[test]
fn violation_count_keeps_growing_beyond_three_strikes() {
    let mut v = ViolationTracker::new();
    for expect in 1..=4u32 {
        assert_eq!(v.record(), expect, "计数应持续递增且不封顶回退");
        assert!(
            v.should_disconnect() == (expect >= fabric_convert::violation::MAX_VIOLATIONS),
            "第 {expect} 次违规的断连判定应与 MAX_VIOLATIONS 口径一致"
        );
    }
    // 第 4 次（>= 3）必须仍断连
    assert!(v.should_disconnect());
}
