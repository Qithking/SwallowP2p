//! allow.toml 最小 Gate（FR-GATE-06）：PeerId × 协议名 × 资源模式，未列出的一律拒绝。
//! 独立使用形态（fabric-cli / serve）的最小安全（R1/R3 交叉需求）。
//!
//! 文件格式：
//! ```toml
//! [[allow]]
//! peer = "12D3KooW..."
//! proto = "/peercap/tcp/1.0.0"
//! target = "127.0.0.1:9090"   # 资源模式；'*' 为单段通配（M1 简化语义，M2 对齐 HttpGw ACL 语义）
//! ```

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::FabricError;
use crate::gate::{Gate, GateDecision, StreamRequest};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllowEntry {
    pub peer: String,
    pub proto: String,
    #[serde(default = "default_target")]
    pub target: String,
}

fn default_target() -> String {
    "*".into()
}

impl AllowEntry {
    pub fn new(peer: impl Into<String>, proto: impl Into<String>) -> Self {
        Self {
            peer: peer.into(),
            proto: proto.into(),
            target: default_target(),
        }
    }

    pub fn with_target(mut self, target: impl Into<String>) -> Self {
        self.target = target.into();
        self
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct AllowFile {
    #[serde(default)]
    allow: Vec<AllowEntry>,
}

#[derive(Debug, Default)]
pub struct AllowFileGate {
    entries: Vec<AllowEntry>,
}

impl AllowFileGate {
    pub fn from_entries(entries: Vec<AllowEntry>) -> Self {
        Self { entries }
    }

    /// 文件不存在 → 空 Gate（全拒，默认拒绝语义 FR-GATE-02）
    pub fn load(path: impl AsRef<Path>) -> Result<Self, FabricError> {
        let path = path.as_ref();
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = std::fs::read_to_string(path)?;
        let file: AllowFile = toml::from_str(&raw)
            .map_err(|e| FabricError::Config(format!("allow.toml 解析失败: {e}")))?;
        Ok(Self { entries: file.allow })
    }

    pub fn add(&mut self, entry: AllowEntry) {
        self.entries.push(entry);
    }

    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), FabricError> {
        let file = AllowFile {
            allow: self.entries.clone(),
        };
        let raw = toml::to_string_pretty(&file)
            .map_err(|e| FabricError::Config(format!("allow.toml 序列化失败: {e}")))?;
        std::fs::write(path, raw)?;
        Ok(())
    }

    pub fn entries(&self) -> &[AllowEntry] {
        &self.entries
    }

    /// peer 精确匹配（或 "*"-任意）× proto 精确（或 "*"）× 资源模式通配
    pub fn matches(&self, peer: &str, proto: &str, target: &str) -> bool {
        self.entries.iter().any(|e| {
            (e.peer == "*" || e.peer == peer)
                && (e.proto == "*" || e.proto == proto)
                && glob_single_star(&e.target, target)
        })
    }
}

/// '*' 单段通配（不跨 '*' 再展开；M1 最小语义——HttpGw ACL 的"仅单段且仅末段"约束见 FR-CONV-08，M3）
/// 转换器资源白名单（PF 6.2~6.5）复用同一匹配语义。
pub(crate) fn glob_single_star(pattern: &str, s: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == s,
        Some((prefix, suffix)) => {
            s.len() >= prefix.len() + suffix.len()
                && s.starts_with(prefix)
                && s.ends_with(suffix)
        }
    }
}

impl Gate for AllowFileGate {
    fn admit(&self, req: &StreamRequest) -> GateDecision {
        if self.matches(req.peer.as_str(), &req.proto, &req.params) {
            GateDecision::Allow
        } else {
            GateDecision::Deny {
                reason: format!(
                    "allow.toml 未列出（peer={} proto={} target={}）——FR-GATE-06 默认拒绝",
                    req.peer, req.proto, req.params
                ),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::peer::PeerId;

    fn gate() -> AllowFileGate {
        AllowFileGate::from_entries(vec![
            AllowEntry::new("12D3KooWPeerA", "/peercap/tcp/1.0.0").with_target("127.0.0.1:9090"),
            AllowEntry::new("12D3KooWPeerB", "*"),
        ])
    }

    #[test]
    fn allow_listed() {
        let g = gate();
        let req = StreamRequest::op(
            PeerId::new("12D3KooWPeerA"),
            "/peercap/tcp/1.0.0",
            "open",
            "127.0.0.1:9090",
        );
        assert_eq!(g.admit(&req), GateDecision::Allow);
    }

    #[test]
    fn deny_unlisted_peer() {
        let g = gate();
        let req = StreamRequest::subflow(PeerId::new("12D3KooWStranger"), "/peercap/tcp/1.0.0");
        assert!(matches!(g.admit(&req), GateDecision::Deny { .. }));
    }

    #[test]
    fn deny_unlisted_target() {
        let g = gate();
        let req = StreamRequest::op(
            PeerId::new("12D3KooWPeerA"),
            "/peercap/tcp/1.0.0",
            "open",
            "10.0.0.1:22",
        );
        assert!(matches!(g.admit(&req), GateDecision::Deny { .. }));
    }

    #[test]
    fn wildcard_peer_proto() {
        let g = gate();
        let req = StreamRequest::subflow(PeerId::new("12D3KooWPeerB"), "/peercap/udp/1.0.0");
        assert_eq!(g.admit(&req), GateDecision::Allow);
    }

    #[test]
    fn toml_roundtrip() {
        let mut g = AllowFileGate::default();
        g.add(AllowEntry::new("12D3KooWX", "/peercap/tcp/1.0.0").with_target("127.0.0.1:22"));
        let dir = std::env::temp_dir().join(format!("fabric-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("allow.toml");
        g.save(&p).unwrap();
        let g2 = AllowFileGate::load(&p).unwrap();
        assert_eq!(g2.entries(), g.entries());
        std::fs::remove_dir_all(&dir).ok();
    }
}
