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
//!
//! 双有效期（PF v1.4 7.4.1，条目级可选字段，未设置 = 不过期——向后兼容现状条目）：
//! - usage_ttl：使用有效期，按墙钟自该消费端**首次使用**起（运行态首用表，不落盘），
//!   到期**硬限制**（拒绝新子流 + serve 定时器断在建会话），条目本身保留，`allow renew` 重置墙钟；
//! - share_ttl：共享有效期，自**开放（登记）**起算（登记时固化 share_expires_at 落盘，重启保真），
//!   到期**自动回收**条目；历史统计保留可查（7.4.2 批次④）。

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::FabricError;
use crate::gate::{Gate, GateDecision, StreamRequest};

/// 当前 Unix 秒（墙钟；早于 epoch 的回拨异常按 0 处理）
pub(crate) fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 条目身份（运行态首用表键的条目维度；文件内重复条目语义上视为同一权限）
fn entry_id(e: &AllowEntry) -> String {
    format!("{}|{}|{}", e.peer, e.proto, e.target)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllowEntry {
    pub peer: String,
    pub proto: String,
    #[serde(default = "default_target")]
    pub target: String,
    /// 使用有效期（秒；None = 不过期）——按墙钟自该消费端首次使用起（PF v1.4 7.4.1）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_ttl: Option<u64>,
    /// 共享有效期（秒；None = 不过期）——自开放（登记）起算
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share_ttl: Option<u64>,
    /// 共享有效期到期时刻（Unix 秒；登记时按 share_ttl 固化落盘，重启保真；None = 不过期）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share_expires_at: Option<u64>,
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
            usage_ttl: None,
            share_ttl: None,
            share_expires_at: None,
        }
    }

    pub fn with_target(mut self, target: impl Into<String>) -> Self {
        self.target = target.into();
        self
    }

    /// 设置使用有效期（秒；0 = 不过期不设置）
    pub fn with_usage_ttl(mut self, secs: u64) -> Self {
        self.usage_ttl = (secs > 0).then_some(secs);
        self
    }

    /// 设置共享有效期（秒；0 = 不过期不设置；同时按当前墙钟固化到期时刻——"自开放起算"）
    pub fn with_share_ttl(mut self, secs: u64) -> Self {
        if secs > 0 {
            self.share_ttl = Some(secs);
            self.share_expires_at = Some(now_secs() + secs);
        }
        self
    }

    /// 共享有效期是否已到期（now 由调用方注入：serve sweep 与单测共用口径）。
    /// share_ttl 有值但 share_expires_at 缺失（手编文件）视为未登记到期时刻 = 不过期。
    pub fn share_expired_at(&self, now: u64) -> bool {
        self.share_expires_at.is_some_and(|t| t <= now)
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
    /// usage 首用起点表（运行态；key = (消费端 PeerId, 条目身份) → 首次放行的墙钟 Unix 秒）。
    /// 不落盘：serve 重启后该端下次使用重新起算（7.4.1"自首次使用起"口径）；Mutex 内部
    /// 可变性使 Gate trait 签名零变更（admit(&self) 内记录首用起点）。
    first_used: Mutex<HashMap<(String, String), u64>>,
}

impl AllowFileGate {
    pub fn from_entries(entries: Vec<AllowEntry>) -> Self {
        Self { entries, first_used: Mutex::new(HashMap::new()) }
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
        Ok(Self { entries: file.allow, first_used: Mutex::new(HashMap::new()) })
    }

    pub fn add(&mut self, entry: AllowEntry) {
        self.entries.push(entry);
    }

    /// 序列化条目集为 allow.toml 文本（快照落盘纯函数：调用方可锁外写盘，不持 Gate 引用）
    pub fn to_toml(entries: &[AllowEntry]) -> Result<String, FabricError> {
        toml::to_string_pretty(&AllowFile { allow: entries.to_vec() })
            .map_err(|e| FabricError::Config(format!("allow.toml 序列化失败: {e}")))
    }

    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), FabricError> {
        let raw = Self::to_toml(&self.entries)?;
        std::fs::write(path, raw)?;
        Ok(())
    }

    pub fn entries(&self) -> &[AllowEntry] {
        &self.entries
    }

    /// 条目可变视图（登记方 share 基准固化等装配期操作用；不改运行态首用表）
    pub fn entries_mut(&mut self) -> &mut [AllowEntry] {
        &mut self.entries
    }

    /// 消费自身取条目集（运行态重读换条目集用）
    pub fn into_entries(self) -> Vec<AllowEntry> {
        self.entries
    }

    /// 以新条目集替换现有条目（CLI 直写文件后 serve reload / 撤销重建用）：
    /// 保留仍命中新条目的 usage 首用记录——reload 不丢墙钟（否则到期中的条目被意外续期）
    pub fn replace_entries(&mut self, entries: Vec<AllowEntry>) {
        let ids: HashSet<String> = entries.iter().map(entry_id).collect();
        self.first_used
            .lock()
            .expect("poisoned")
            .retain(|(_, id), _| ids.contains(id));
        self.entries = entries;
    }

    /// 使用有效期续期（PF v1.4 7.4.1）：重置该消费端匹配条目的墙钟起点——清除首用记录，
    /// 该端下次使用重新起算（条目保留语义下的恢复操作）。返回重置的条目数（0 = 无匹配）。
    /// peer="*" 为通配续期（设备页一级行口径，与 allow_revoke 的同组跨端下线对称）：
    /// 忽略条目 peer 字段、清除命中条目下全部对端的首用记录（整组墙钟重置）。
    pub fn renew_usage(&self, peer: &str, proto: &str, target: &str) -> usize {
        let mut fu = self.first_used.lock().expect("poisoned");
        let mut n = 0;
        for e in &self.entries {
            if e.usage_ttl.is_some() && entry_matches(e, peer, proto, target) {
                let eid = entry_id(e);
                if peer == "*" {
                    // 通配续期：首用记录键为真实 peer_id，须清除该条目下所有对端
                    fu.retain(|(_p, id), _| id != &eid);
                } else {
                    fu.remove(&(peer.to_string(), eid));
                }
                n += 1;
            }
        }
        n
    }

    /// 共享有效期到期回收（PF v1.4 7.4.1）：到期条目下线，返回回收条目（serve 层断在建
    /// 会话；条目已下线、历史统计保留）。被回收条目的 usage 首用记录一并清理（内存卫生）。
    pub fn sweep_share_expired(&mut self, now: u64) -> Vec<AllowEntry> {
        let expired: Vec<AllowEntry> = self
            .entries
            .iter()
            .filter(|e| e.share_expired_at(now))
            .cloned()
            .collect();
        if expired.is_empty() {
            return expired;
        }
        let ids: HashSet<String> = expired.iter().map(entry_id).collect();
        self.first_used
            .lock()
            .expect("poisoned")
            .retain(|(_, id), _| !ids.contains(id));
        self.entries.retain(|e| !e.share_expired_at(now));
        expired
    }

    /// usage 到期清单（serve 定时器断会话数据源）：到期条目的
    /// (消费端 PeerId, 条目 proto 模式, 条目 target 模式)；断会话匹配由 serve 层执行。
    pub fn usage_expired(&self, now: u64) -> Vec<(String, String, String)> {
        let fu = self.first_used.lock().expect("poisoned");
        let mut out = Vec::new();
        for ((peer, id), t0) in fu.iter() {
            let Some(e) = self.entries.iter().find(|e| entry_id(e) == *id) else {
                continue;
            };
            let Some(ttl) = e.usage_ttl else { continue };
            if *t0 + ttl <= now {
                out.push((peer.clone(), e.proto.clone(), e.target.clone()));
            }
        }
        out
    }

    /// 全量首用记录读面（PF v2.0.1 TTL 显示面查询数据源；低频查询）：展开首用表为
    /// (消费端 PeerId, 条目 peer 模式, 条目 proto 模式, 条目 target 模式, 首用 Unix 秒) 行——
    /// 条目自身模式三元组随行携带（通配条目首用键含条目 peer="*"，绑定层按行精确归位）；
    /// 条目已替换/回收的残留记录跳过（与 usage_expired 同口径）；按行排序保证输出稳定。
    pub fn usage_starts(&self) -> Vec<(String, String, String, String, u64)> {
        let fu = self.first_used.lock().expect("poisoned");
        let mut out: Vec<(String, String, String, String, u64)> = fu
            .iter()
            .filter_map(|((peer, id), t0)| {
                let e = self.entries.iter().find(|e| entry_id(e) == *id)?;
                Some((peer.clone(), e.peer.clone(), e.proto.clone(), e.target.clone(), *t0))
            })
            .collect();
        out.sort();
        out
    }

    /// 指定对端×条目的首用起点（AUTH 简报 grant_brief.usage_start 填充源；未首用 = None）
    pub fn first_used_of(&self, peer: &str, e: &AllowEntry) -> Option<u64> {
        self.first_used
            .lock()
            .expect("poisoned")
            .get(&(peer.to_string(), entry_id(e)))
            .copied()
    }

    /// admit 的可注入墙钟版本（生产 admit 走真实墙钟；TTL 语义单测注入时刻）。
    /// 使用有效期裁决（7.4.1）：匹配条目中任一条目 usage 到期 → Deny（保守：交集语义）；
    /// 未到期 → Allow 并为首次命中的条目记录首用起点；Deny 不记首用（未使用不计时）。
    pub fn admit_at(&self, req: &StreamRequest, now: u64) -> GateDecision {
        let mut fu = self.first_used.lock().expect("poisoned");
        let peer_str = req.peer.as_str();
        let mut listed = false;
        let mut expired = false;
        let mut firsts: Vec<(String, String)> = Vec::new();
        for e in &self.entries {
            let hit = entry_matches(e, peer_str, &req.proto, &req.params);
            if !hit {
                continue;
            }
            listed = true;
            let Some(ttl) = e.usage_ttl else { continue };
            let key = (peer_str.to_string(), entry_id(e));
            match fu.get(&key) {
                Some(&t0) if t0 + ttl <= now => expired = true,
                Some(_) => {}
                None => firsts.push(key),
            }
        }
        if expired {
            return GateDecision::Deny {
                reason: "usage_ttl 到期：该端该权限使用有效期已尽（PF v1.4 7.4.1 硬限制；条目保留，allow renew 可续期）".into(),
            };
        }
        for k in firsts {
            fu.insert(k, now);
        }
        if listed {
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

    /// peer 精确匹配（或 "*"-任意）× proto 精确（或 "*"）× 资源模式通配
    pub fn matches(&self, peer: &str, proto: &str, target: &str) -> bool {
        self.entries.iter().any(|e| entry_matches(e, peer, proto, target))
    }
}

/// 条目三元组匹配谓词（admit_at / matches / renew_usage 三处共用）：
/// 条目字段 "*" = 任意；调用方 peer == "*"（renew_usage 通配续期口径）= 忽略条目 peer
/// 字段；target 走 glob_single_star 单段通配。
fn entry_matches(e: &AllowEntry, peer: &str, proto: &str, target: &str) -> bool {
    (peer == "*" || e.peer == "*" || e.peer == peer)
        && (e.proto == "*" || e.proto == proto)
        && glob_single_star(&e.target, target)
}

/// '*' 单段通配（不跨 '*' 再展开；M1 最小语义——HttpGw ACL 的"仅单段且仅末段"约束见 FR-CONV-08，M3）
/// 转换器资源白名单（PF 6.2~6.5）与 fabric-node 到期断会话的条目匹配（7.4.1）复用同一语义。
pub fn glob_single_star(pattern: &str, s: &str) -> bool {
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
        // 生产路径走真实墙钟；TTL 判定与首用记录见 admit_at（7.4.1）
        self.admit_at(req, now_secs())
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

    // ---------- 批次③：条目双有效期（PF v1.4 7.4.1） ----------

    /// op 形态请求构造（tcp 协议 + 具体 target）
    fn ttl_req(peer: &str, target: &str) -> StreamRequest {
        StreamRequest::op(PeerId::new(peer), "/peercap/tcp/1.0.0", "open", target)
    }

    /// usage 条目（usage_ttl=100）
    fn usage_entry(peer: &str, target: &str) -> AllowEntry {
        AllowEntry::new(peer, "/peercap/tcp/1.0.0")
            .with_target(target)
            .with_usage_ttl(100)
    }

    #[test]
    fn ttl_backward_compatible_no_ttl_fields() {
        // 向后兼容：v1.4 之前条目（无 TTL 字段）解析成功 = 不过期
        let f: AllowFile = toml::from_str(
            "[[allow]]\npeer = \"12D3KooWA\"\nproto = \"/peercap/tcp/1.0.0\"\ntarget = \"127.0.0.1:1\"\n",
        )
        .unwrap();
        let e = &f.allow[0];
        assert!(e.usage_ttl.is_none() && e.share_ttl.is_none() && e.share_expires_at.is_none());
    }

    #[test]
    fn ttl_roundtrip_share_expires_at_persisted() {
        let mut g = AllowFileGate::default();
        g.add(
            usage_entry("12D3KooWA", "127.0.0.1:1").with_share_ttl(600),
        );
        let dir = std::env::temp_dir().join(format!("fabric-test-ttl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("allow.toml");
        g.save(&p).unwrap();
        let g2 = AllowFileGate::load(&p).unwrap();
        let e = &g2.entries()[0];
        assert_eq!(e.usage_ttl, Some(100));
        assert_eq!(e.share_ttl, Some(600));
        // share_expires_at 登记时固化落盘（重启保真"自开放起算"）
        assert!(e.share_expires_at.is_some_and(|t| t > now_secs()));
        // 显式 0 = 不过期不设置
        let e0 = AllowEntry::new("p", "proto").with_usage_ttl(0).with_share_ttl(0);
        assert!(e0.usage_ttl.is_none() && e0.share_ttl.is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn usage_ttl_first_use_then_hard_limit() {
        let g = AllowFileGate::from_entries(vec![
            usage_entry("12D3KooWA", "127.0.0.1:1"),
            AllowEntry::new("12D3KooWB", "/peercap/tcp/1.0.0").with_target("127.0.0.1:1"),
        ]);
        // 首次使用记墙钟起点（首用前未计时）
        assert_eq!(g.admit_at(&ttl_req("12D3KooWA", "127.0.0.1:1"), 1000), GateDecision::Allow);
        assert_eq!(g.admit_at(&ttl_req("12D3KooWA", "127.0.0.1:1"), 1099), GateDecision::Allow);
        // 到期硬限制：拒绝新子流（7.4.1）
        assert!(matches!(
            g.admit_at(&ttl_req("12D3KooWA", "127.0.0.1:1"), 1100),
            GateDecision::Deny { .. }
        ));
        // 条目保留（usage 到期不下线条目）
        assert_eq!(g.entries().len(), 2);
        // 其它消费端不受影响（未使用无首用记录 → 放行）
        assert_eq!(g.admit_at(&ttl_req("12D3KooWB", "127.0.0.1:1"), 1100), GateDecision::Allow);
    }

    #[test]
    fn usage_ttl_renew_resets_wall_clock() {
        let g = AllowFileGate::from_entries(vec![usage_entry("12D3KooWA", "127.0.0.1:1")]);
        assert_eq!(g.admit_at(&ttl_req("12D3KooWA", "127.0.0.1:1"), 1000), GateDecision::Allow);
        assert!(matches!(
            g.admit_at(&ttl_req("12D3KooWA", "127.0.0.1:1"), 1100),
            GateDecision::Deny { .. }
        ));
        // 续期：重置墙钟起点（该端下次使用重新起算）
        assert_eq!(g.renew_usage("12D3KooWA", "/peercap/tcp/1.0.0", "127.0.0.1:1"), 1);
        assert_eq!(g.admit_at(&ttl_req("12D3KooWA", "127.0.0.1:1"), 1100), GateDecision::Allow);
        // 新一轮到期
        assert!(matches!(
            g.admit_at(&ttl_req("12D3KooWA", "127.0.0.1:1"), 1200),
            GateDecision::Deny { .. }
        ));
        // 无匹配的 usage 条目续期 = 0
        assert_eq!(g.renew_usage("12D3KooWNope", "*", "*"), 0);
    }

    #[test]
    fn share_ttl_sweep_reclaims_expired_entries() {
        let entry = |peer: &str, target: &str, exp: u64| AllowEntry {
            usage_ttl: None,
            share_ttl: Some(600),
            share_expires_at: Some(exp),
            ..usage_entry(peer, target)
        };
        let mut g = AllowFileGate::from_entries(vec![
            entry("12D3KooWA", "127.0.0.1:1", 500),  // 将到期
            entry("12D3KooWB", "127.0.0.1:1", 9999), // 未到期
            AllowEntry::new("12D3KooWC", "*"),       // 无 TTL
        ]);
        assert_eq!(g.admit_at(&ttl_req("12D3KooWA", "127.0.0.1:1"), 10), GateDecision::Allow);
        // t=500：到期条目回收，其余保留（7.4.1：条目下线，统计保留）
        let reclaimed = g.sweep_share_expired(500);
        assert_eq!(reclaimed.len(), 1);
        assert_eq!(reclaimed[0].peer, "12D3KooWA");
        assert_eq!(g.entries().len(), 2);
        // 回收后该端该权限默认拒绝（条目已下线）
        assert!(matches!(
            g.admit_at(&ttl_req("12D3KooWA", "127.0.0.1:1"), 600),
            GateDecision::Deny { .. }
        ));
    }

    #[test]
    fn reload_replace_entries_keeps_usage_state() {
        let mut g = AllowFileGate::from_entries(vec![usage_entry("12D3KooWA", "127.0.0.1:1")]);
        assert_eq!(g.admit_at(&ttl_req("12D3KooWA", "127.0.0.1:1"), 1000), GateDecision::Allow);
        // reload：CLI 侧改文件后 serve 重读（replace_entries 保留仍命中条目的首用记录）
        g.replace_entries(vec![usage_entry("12D3KooWA", "127.0.0.1:1")]);
        // 到期判定仍有效——reload 不丢墙钟（否则到期中的条目被意外续期）
        assert!(matches!(
            g.admit_at(&ttl_req("12D3KooWA", "127.0.0.1:1"), 1100),
            GateDecision::Deny { .. }
        ));
        // 条目集变化后失效记录随条目消失被清理
        g.replace_entries(vec![]);
        assert!(g.usage_expired(1100).is_empty());
    }

    // ---------- PF v2.0.1：首用记录读面（TTL 显示面 grant_brief 数据源） ----------

    #[test]
    fn usage_starts_and_first_used_of() {
        let g = AllowFileGate::from_entries(vec![
            usage_entry("12D3KooWA", "127.0.0.1:1"), // 精确 peer 条目
            AllowEntry::new("*", "/peercap/udp/1.0.0")
                .with_target("*")
                .with_usage_ttl(200), // 通配 peer 条目（异协议，不与本请求同命中）
        ]);
        // 未首用：读面为空、first_used_of = None
        assert!(g.usage_starts().is_empty());
        assert_eq!(g.first_used_of("12D3KooWA", &g.entries()[0]), None);
        // 首用（admit_at 注入墙钟）：记录齐出，条目模式三元组随行携带
        assert_eq!(g.admit_at(&ttl_req("12D3KooWA", "127.0.0.1:1"), 1000), GateDecision::Allow);
        let rows = g.usage_starts();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, "12D3KooWA"); // 消费端
        assert_eq!(rows[0].1, "12D3KooWA"); // 条目 peer
        assert_eq!(rows[0].2, "/peercap/tcp/1.0.0");
        assert_eq!(rows[0].3, "127.0.0.1:1");
        assert_eq!(rows[0].4, 1000); // 首用 Unix 秒
        assert_eq!(g.first_used_of("12D3KooWA", &g.entries()[0]), Some(1000));
        // 未命中条目（异协议）与他端互不串扰
        assert_eq!(g.first_used_of("12D3KooWA", &g.entries()[1]), None);
        // 续期清零：renew_usage 后首用表该条目记录消失（倒计时重置语义）
        g.renew_usage("12D3KooWA", "/peercap/tcp/1.0.0", "127.0.0.1:1");
        assert!(g.usage_starts().is_empty());
    }

    #[test]
    fn usage_starts_stale_record_skipped_and_sorted() {
        let mut g = AllowFileGate::from_entries(vec![
            usage_entry("12D3KooWB", "127.0.0.1:2"),
            usage_entry("12D3KooWA", "127.0.0.1:1"),
        ]);
        assert_eq!(g.admit_at(&ttl_req("12D3KooWB", "127.0.0.1:2"), 5), GateDecision::Allow);
        assert_eq!(g.admit_at(&ttl_req("12D3KooWA", "127.0.0.1:1"), 3), GateDecision::Allow);
        // 按行排序输出（peer 升序），不受 HashMap 迭代顺序影响
        let rows = g.usage_starts();
        assert_eq!(rows.len(), 2);
        assert!(rows[0].0 <= rows[1].0, "输出按消费端 PeerId 排序");
        // 条目被替换移除后，残留首用记录跳过（与 usage_expired 同口径）
        g.replace_entries(vec![usage_entry("12D3KooWA", "127.0.0.1:1")]);
        let rows = g.usage_starts();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, "12D3KooWA");
    }
}
