//! Gate 挂钩（FR-GATE-01）：基座只定义"何时必须问"，不定义"答案是什么"。
//! - 默认拒绝（FR-GATE-02）：未注册 Gate 时一切 admit 位置直接 Deny；
//! - 三必问时机（FR-GATE-03①②③）+ 撤销主动通道（FR-GATE-03④，PFR v1.2 增补）；
//! - Pending 挂起（FR-GATE-04）：默认 60s 超时即 Deny，票据 resolve 定义挂 D-REQ-03。

use std::time::Duration;

use crate::peer::PeerId;

/// Pending 挂起默认超时（FR-GATE-04：超时即 Deny）
pub const PENDING_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamRequest {
    /// 对端身份（Noise 握手已验证的 PeerId）
    pub peer: PeerId,
    /// 目标转换器协议名（即注册名）
    pub proto: String,
    /// 请求-响应类 op（流式子流为 None）
    pub op: Option<String>,
    /// 资源参数（端口/路径/目标…），供上层核对；M1 以字符串摘要承载，M2 结构化
    pub params: String,
}

impl StreamRequest {
    pub fn subflow(peer: PeerId, proto: impl Into<String>) -> Self {
        Self {
            peer,
            proto: proto.into(),
            op: None,
            params: String::new(),
        }
    }

    pub fn op(peer: PeerId, proto: impl Into<String>, op: impl Into<String>, params: impl Into<String>) -> Self {
        Self {
            peer,
            proto: proto.into(),
            op: Some(op.into()),
            params: params.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateDecision {
    Allow,
    Deny { reason: String },
    /// 上层人工确认等场景；基座挂起并计时（默认 60s 超时即 Deny）。
    /// 票据产生与 resolve 全在上层（FR-BIND-03 / D-REQ-03）。
    Pending { ticket: String },
}

/// 准入回调接口（红线：实现内零授权语义——上层注入策略）
pub trait Gate: Send + Sync + 'static {
    fn admit(&self, req: &StreamRequest) -> GateDecision;

    /// 流式会话周期复核间隔（FR-GATE-03③，默认 30s）
    fn recheck_interval(&self) -> Duration {
        crate::GATE_RECHECK
    }
}

/// 默认拒绝 Gate（FR-GATE-02）：未注册上层策略时的内置兜底——开箱即安全。
pub struct DefaultDenyGate;

impl Gate for DefaultDenyGate {
    fn admit(&self, _req: &StreamRequest) -> GateDecision {
        GateDecision::Deny {
            reason: "default-deny（未注册 Gate，一切共享被拒——FR-GATE-02）".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// AC-M1-03（需求侧语义）：无 Gate / 默认 Gate 时发起任意共享 → 一切被拒
    #[test]
    fn default_deny_all() {
        let g = DefaultDenyGate;
        for proto in ["/peercap/tcp/1.0.0", "/peercap/cast/1.0.0", "/anything/1.0.0"] {
            let d = g.admit(&StreamRequest::subflow(PeerId::new("12D3KooWTest"), proto));
            assert!(matches!(d, GateDecision::Deny { .. }), "proto {proto} must be denied");
        }
    }
}
