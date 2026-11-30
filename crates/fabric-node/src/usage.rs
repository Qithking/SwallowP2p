//! 使用统计（PF v1.4 7.4.2 / PFR FR-STAT-01~03）：权限维度会话记账 + 本地滚动日志 + 聚合持久化。
//!
//! 红线划界：基座只记账事实（准入 / 关闭 / 时长 / 字节），不落审计语义（FR-STAT-02）。
//! - 明细：`~/.fabric/usage/events.jsonl`（逐次明细；超 10k 条 / 10MB 滚动回收最老，保留最近一半）
//! - 聚合：`~/.fabric/usage/agg.json`（统计最小集四元组：次数 / 累计时长 / 字节量 / 最近一次；
//!   滚动不影响聚合，重启自 agg.json 恢复）
//! - 视角：入站会话 = 源端视角（owner=本端、consumer=对端）；出站会话 = 消费端视角（owner=对端）

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::group::{GroupEntry, GroupUsageAgg};
use crate::ConnDirection;

/// 明细滚动上限：10k 条（FR-STAT-01）
const MAX_EVENTS: u64 = 10_000;
/// 明细滚动上限：10MB（FR-STAT-01）
const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;
/// 滚动回收保留比例（超限后保留最近一半，避免逐条追加都触发回收）
const ROTATE_KEEP_RATIO: u64 = 2;

/// 聚合键（owner×consumer×proto×target；与组视图 usage 动作同构）
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct UsageKey {
    owner: String,
    consumer: String,
    proto: String,
    target: String,
}

/// 逐次明细事件（events.jsonl 每行一条；admit 无字节/时长，close 携带会话事实）
#[derive(Debug, Serialize, Deserialize)]
struct UsageEvent {
    /// 事件时刻（Unix 秒）
    ts: u64,
    /// admit（Gate 放行）/ close（会话收尾）
    kind: &'static str,
    /// in（源端视角）/ out（消费端视角）
    dir: &'static str,
    /// 对端 PeerId
    peer: String,
    proto: String,
    target: String,
    #[serde(skip_serializing_if = "is_zero")]
    bytes_tx: u64,
    #[serde(skip_serializing_if = "is_zero")]
    bytes_rx: u64,
    #[serde(skip_serializing_if = "is_zero")]
    secs: u64,
}

fn is_zero(v: &u64) -> bool {
    *v == 0
}

/// 统计四元组（FR-STAT-03 最小集：次数 / 字节量 / 累计时长 / 最近一次时间）
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct UsageQuad {
    pub count: u64,
    pub bytes: u64,
    pub secs: u64,
    pub last_at: u64,
}

impl UsageQuad {
    fn add(&mut self, a: &GroupUsageAgg) {
        self.count += a.count;
        self.bytes += a.bytes;
        self.secs += a.secs;
        self.last_at = self.last_at.max(a.last_at);
    }
}

/// 单对端用量汇总（fabric peers 权限维度，FR-STAT-04）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PeerUsageSummary {
    /// 源端视角：本机开放给该端的资源被用量
    pub as_source: UsageQuad,
    /// 消费端视角：本机使用该端资源的用量
    pub as_consumer: UsageQuad,
}

/// 使用统计账本（FR-STAT-01）：明细滚动日志 + 聚合持久化；线程安全。
pub struct UsageLog {
    /// 本端 PeerId（owner / consumer 视角填写）
    self_peer: String,
    /// usage 目录（默认 ~/.fabric/usage/）
    dir: PathBuf,
    max_events: u64,
    max_file_bytes: u64,
    /// 聚合值（统计最小集；重启自 agg.json 恢复，滚动不影响）
    agg: Mutex<HashMap<UsageKey, GroupUsageAgg>>,
    /// 明细文件当前行数（滚动判定基准）
    file_lines: AtomicU64,
    /// 明细文件当前字节数（滚动判定基准）
    file_bytes: AtomicU64,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl UsageLog {
    /// 打开账本（缺省上限）：创建目录、恢复聚合、统计明细现状（滚动判定基准）
    pub fn new(dir: PathBuf, self_peer: &str) -> Self {
        Self::with_limits(dir, self_peer, MAX_EVENTS, MAX_FILE_BYTES)
    }

    /// 打开账本（可注入上限，测试滚动语义用）
    pub(crate) fn with_limits(
        dir: PathBuf,
        self_peer: &str,
        max_events: u64,
        max_file_bytes: u64,
    ) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        let (lines, bytes) = stat_events(&events_path(&dir));
        let agg = load_agg(&agg_path(&dir));
        Self {
            self_peer: self_peer.to_string(),
            dir,
            max_events,
            max_file_bytes,
            agg: Mutex::new(agg),
            file_lines: AtomicU64::new(lines),
            file_bytes: AtomicU64::new(bytes),
        }
    }

    /// 准入记账（FR-STAT-01：登记方 Gate 放行时本地记账；消费端发起不记 admit）
    pub(crate) fn record_admit(&self, dir: ConnDirection, peer: &str, proto: &str, target: &str) {
        let ev = UsageEvent {
            ts: now_secs(),
            kind: "admit",
            dir: dir_str(dir),
            peer: peer.to_string(),
            proto: proto.to_string(),
            target: target.to_string(),
            bytes_tx: 0,
            bytes_rx: 0,
            secs: 0,
        };
        self.append_event(&ev);
    }

    /// 关闭记账（FR-STAT-01/03：会话收尾事实 → 明细 + 聚合四元组 + 聚合持久化）
    // 参数即 UsageEvent 字段一一对应，合并会破坏调用侧可读性（对齐 print_submit/tunnel_open 豁免口径）
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record_close(
        &self,
        dir: ConnDirection,
        peer: &str,
        proto: &str,
        target: &str,
        bytes_tx: u64,
        bytes_rx: u64,
        secs: u64,
    ) {
        let ts = now_secs();
        let ev = UsageEvent {
            ts,
            kind: "close",
            dir: dir_str(dir),
            peer: peer.to_string(),
            proto: proto.to_string(),
            target: target.to_string(),
            bytes_tx,
            bytes_rx,
            secs,
        };
        self.append_event(&ev);
        // 聚合：视角决定 owner/consumer（源端=owner / 消费端=consumer）
        let (owner, consumer) = match dir {
            ConnDirection::Inbound => (self.self_peer.clone(), peer.to_string()),
            ConnDirection::Outbound => (peer.to_string(), self.self_peer.clone()),
        };
        let key = UsageKey {
            owner: owner.clone(),
            consumer: consumer.clone(),
            proto: proto.to_string(),
            target: target.to_string(),
        };
        let mut map = self.agg.lock().unwrap();
        let a = map
            .entry(key)
            .or_insert_with(|| GroupUsageAgg {
                owner,
                consumer,
                proto: proto.to_string(),
                target: target.to_string(),
                count: 0,
                bytes: 0,
                secs: 0,
                last_at: 0,
            });
        a.count += 1;
        a.bytes += bytes_tx + bytes_rx;
        a.secs += secs;
        a.last_at = a.last_at.max(ts);
        drop(map);
        self.persist_agg();
    }

    /// 聚合快照（按 owner/consumer/proto/target 排序；三视图查询面数据源，FR-STAT-04）
    pub fn aggs(&self) -> Vec<GroupUsageAgg> {
        let mut v: Vec<GroupUsageAgg> = self.agg.lock().unwrap().values().cloned().collect();
        v.sort_by(|a, b| {
            (&a.owner, &a.consumer, &a.proto, &a.target)
                .cmp(&(&b.owner, &b.consumer, &b.proto, &b.target))
        });
        v
    }

    /// 权限维度三视图拆分（FR-STAT-04）：源端（开放权限 → 被哪些端用）/ 消费端（可用权限 → 我的用量）
    pub fn views(&self) -> (Vec<GroupUsageAgg>, Vec<GroupUsageAgg>) {
        let aggs = self.aggs();
        let source = aggs
            .iter()
            .filter(|a| a.owner == self.self_peer)
            .cloned()
            .collect();
        let consumer = aggs
            .iter()
            .filter(|a| a.consumer == self.self_peer)
            .cloned()
            .collect();
        (source, consumer)
    }

    /// 按对端汇总用量（fabric peers 权限维度；双向四元组求和，FR-STAT-04）
    pub fn peer_summary(&self, peer: &str) -> PeerUsageSummary {
        let mut s = PeerUsageSummary::default();
        for a in self.agg.lock().unwrap().values() {
            if a.owner == self.self_peer && a.consumer == peer {
                s.as_source.add(a);
            } else if a.consumer == self.self_peer && a.owner == peer {
                s.as_consumer.add(a);
            }
        }
        s
    }

    /// 明细追加 + 滚动检查（追加失败静默：记账不反压会话面）
    fn append_event(&self, ev: &UsageEvent) {
        let Ok(mut line) = serde_json::to_string(ev) else {
            return;
        };
        line.push('\n');
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(events_path(&self.dir))
        {
            if f.write_all(line.as_bytes()).is_ok() {
                self.file_lines.fetch_add(1, Ordering::Relaxed);
                self.file_bytes.fetch_add(line.len() as u64, Ordering::Relaxed);
            }
        }
        self.maybe_rotate();
    }

    /// 滚动回收（FR-STAT-01：超 10k 条 / 10MB 回收最老明细，保留最近一半；
    /// 聚合值独立持久化于 agg.json，不受滚动影响）
    fn maybe_rotate(&self) {
        if self.file_lines.load(Ordering::Relaxed) <= self.max_events
            && self.file_bytes.load(Ordering::Relaxed) <= self.max_file_bytes
        {
            return;
        }
        let keep = (self.max_events / ROTATE_KEEP_RATIO).max(1) as usize;
        let Ok(text) = std::fs::read_to_string(events_path(&self.dir)) else {
            return;
        };
        let lines: Vec<&str> = text.lines().collect();
        let start = lines.len().saturating_sub(keep);
        let mut body = lines[start..].join("\n");
        if !body.is_empty() {
            body.push('\n');
        }
        let tmp = self.dir.join("events.jsonl.tmp");
        let path = events_path(&self.dir);
        if std::fs::write(&tmp, body).is_ok() && std::fs::rename(&tmp, &path).is_ok() {
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            self.file_lines
                .store((lines.len() - start) as u64, Ordering::Relaxed);
            self.file_bytes.store(size, Ordering::Relaxed);
            tracing::info!(kept = lines.len() - start, "使用明细滚动回收（聚合值不受影响，FR-STAT-01）");
        }
    }

    /// 聚合持久化（tmp + rename 原子重写；每次关闭记账后落盘，重启恢复）
    fn persist_agg(&self) {
        let aggs: Vec<GroupUsageAgg> = self.agg.lock().unwrap().values().cloned().collect();
        if let Ok(text) = serde_json::to_string(&aggs) {
            let tmp = self.dir.join("agg.json.tmp");
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(&tmp, agg_path(&self.dir));
            }
        }
    }
}

fn dir_str(d: ConnDirection) -> &'static str {
    match d {
        ConnDirection::Inbound => "in",
        ConnDirection::Outbound => "out",
    }
}

fn events_path(dir: &Path) -> PathBuf {
    dir.join("events.jsonl")
}

fn agg_path(dir: &Path) -> PathBuf {
    dir.join("agg.json")
}

/// 启动时统计明细现状（行数 / 字节数，滚动判定基准；上限内单次遍历）
fn stat_events(path: &Path) -> (u64, u64) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return (0, 0);
    };
    let lines = text.lines().count() as u64;
    let bytes = text.len() as u64;
    (lines, bytes)
}

/// 启动时自 agg.json 恢复聚合（聚合值不受滚动影响，FR-STAT-01）
fn load_agg(path: &Path) -> HashMap<UsageKey, GroupUsageAgg> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };
    let Ok(list) = serde_json::from_str::<Vec<GroupUsageAgg>>(&text) else {
        return HashMap::new();
    };
    list.into_iter()
        .map(|a| {
            (
                UsageKey {
                    owner: a.owner.clone(),
                    consumer: a.consumer.clone(),
                    proto: a.proto.clone(),
                    target: a.target.clone(),
                },
                a,
            )
        })
        .collect()
}

/// 组登记条目与会话 (proto, target) 匹配（proto 全名或 *；target 与 allow 条目同语义：
/// 精确值或单段通配，glob_single_star）
fn entry_matches(e: &GroupEntry, proto: &str, target: &str) -> bool {
    let proto_hit = e.proto == "*" || e.proto == proto;
    let target_hit = e.target == "*"
        || e.target == target
        || fabric_convert::allowfile::glob_single_star(&e.target, target);
    proto_hit && target_hit
}

/// 组场景使用事件实时上报（FR-STAT-02：登记方 → G usage 动作汇聚组视图）。
///
/// 触发条件：会话 (proto,target) 命中本节点组登记条目（owner=本端）；纯 allow.toml
/// 本地开放条目不上报。G 角色 = 本地池直接汇聚（自拨子流无意义）；成员角色 = 经 usage
/// 动作实时上报，fire-and-forget——G 离线不重试不阻塞（4.7.5 离线语义：组视图容忍缺失）。
pub(crate) fn report_group_usage_if_group(
    node: &std::sync::Arc<crate::node::FabricNode>,
    peer: &str,
    proto: &str,
    target: &str,
    bytes: u64,
    secs: u64,
) {
    let own = node.group.own_peer_id().to_string();
    let entries = if node.group.enabled() {
        node.group.entries()
    } else {
        node.group.local_snapshot().entries
    };
    if !entries.iter().any(|e| e.owner == own && entry_matches(e, proto, target)) {
        return;
    }
    let ev = crate::group::GroupUsageEvent {
        owner: own.clone(),
        consumer: peer.to_string(),
        proto: proto.to_string(),
        target: target.to_string(),
        bytes,
        secs,
        last_at: now_secs(),
    };
    if node.group.enabled() {
        // G 角色：本地池直接汇聚（G 自己的登记条目，usage 动作自拨无意义）
        let _ = node.group.report_usage(&own, std::slice::from_ref(&ev));
    } else {
        // 成员角色：实时上报 G（fire-and-forget，不阻塞会话收尾）
        let Some(addr) = node.group.local_snapshot().g_addr.clone() else {
            return;
        };
        let node = node.clone();
        tokio::spawn(async move {
            if let Err(e) = crate::group::group_usage_report(&node, &addr, vec![ev]).await {
                tracing::debug!("组使用事件实时上报失败（G 离线不重试，FR-STAT-02）: {e}");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 每测试独立临时目录（进程内序号避免并发冲突）
    fn tmp_dir(tag: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "fabric-usage-test-{}-{tag}-{n}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    const SELF: &str = "12D3KooWSelfPeer";

    /// 统计四元组（FR-STAT-03）：次数/字节/时长/最近一次 + 双视角 owner/consumer 正确
    #[test]
    fn quad_aggregation_and_views() {
        let dir = tmp_dir("quad");
        let log = UsageLog::new(dir, SELF);
        // 源端视角：入站两笔（B 消费本端资源）
        log.record_admit(ConnDirection::Inbound, "B", "/p/tcp/1.0.0", "h:1");
        log.record_close(ConnDirection::Inbound, "B", "/p/tcp/1.0.0", "h:1", 100, 200, 30);
        log.record_close(ConnDirection::Inbound, "B", "/p/tcp/1.0.0", "h:1", 10, 20, 5);
        // 消费端视角：出站一笔（本端消费 A 资源）
        log.record_close(ConnDirection::Outbound, "A", "/p/tcp/1.0.0", "h:2", 50, 60, 9);

        let (source, consumer) = log.views();
        assert_eq!(source.len(), 1, "源端视角 = owner 为本端的聚合");
        let s = &source[0];
        assert_eq!((s.owner.as_str(), s.consumer.as_str()), (SELF, "B"));
        assert_eq!((s.count, s.bytes, s.secs), (2, 330, 35), "四元组累计正确");
        assert!(s.last_at > 0, "最近一次时间已记");
        assert_eq!(consumer.len(), 1, "消费端视角 = consumer 为本端的聚合");
        let c = &consumer[0];
        assert_eq!((c.owner.as_str(), c.consumer.as_str()), ("A", SELF));
        assert_eq!((c.count, c.bytes, c.secs), (1, 110, 9));

        // 按对端汇总（peers 权限维度）
        let pb = log.peer_summary("B");
        assert_eq!(pb.as_source.count, 2);
        assert_eq!(pb.as_consumer.count, 0);
        let pa = log.peer_summary("A");
        assert_eq!(pa.as_consumer.count, 1);
        assert_eq!(pa.as_source.count, 0);
    }

    /// 聚合值持久化：重启（重开账本）后聚合恢复，不受明细滚动影响（FR-STAT-01）
    #[test]
    fn agg_persist_reload() {
        let dir = tmp_dir("persist");
        {
            let log = UsageLog::new(dir.clone(), SELF);
            log.record_close(ConnDirection::Inbound, "B", "/p/tcp/1.0.0", "h:1", 7, 8, 3);
        }
        let log = UsageLog::new(dir, SELF);
        let aggs = log.aggs();
        assert_eq!(aggs.len(), 1, "重启后聚合自 agg.json 恢复");
        assert_eq!((aggs[0].count, aggs[0].bytes, aggs[0].secs), (1, 15, 3));
        // 追加继续累加（非覆盖）
        log.record_close(ConnDirection::Inbound, "B", "/p/tcp/1.0.0", "h:1", 1, 1, 1);
        let aggs = log.aggs();
        assert_eq!((aggs[0].count, aggs[0].bytes), (2, 17));
    }

    /// 滚动回收：明细超限回收最老（保留一半），聚合值不受影响（FR-STAT-01 验收）
    #[test]
    fn rotate_keeps_aggregation() {
        let dir = tmp_dir("rotate");
        // 注入小上限：10 条触发滚动
        let log = UsageLog::with_limits(dir.clone(), SELF, 10, MAX_FILE_BYTES);
        for i in 0..25u64 {
            log.record_close(
                ConnDirection::Inbound,
                "B",
                "/p/tcp/1.0.0",
                &format!("h:{i}"),
                1,
                1,
                1,
            );
        }
        // 明细已滚动：行数 ≤ 上限（保留最近一半再追加）
        let text =
            std::fs::read_to_string(dir.join("events.jsonl")).expect("明细文件存在");
        assert!(
            text.lines().count() <= 10,
            "滚动后明细行数 ≤ 上限，实际 {}",
            text.lines().count()
        );
        assert!(text.lines().count() > 0);
        // 聚合不受滚动影响：25 笔全部入账
        let aggs = log.aggs();
        let total: u64 = aggs.iter().map(|a| a.count).sum();
        assert_eq!(total, 25, "滚动回收后聚合值不变（FR-STAT-01）");
    }

    /// 组登记条目匹配：proto 全名或 *、target 精确或单段通配（与 allow 条目同语义）
    #[test]
    fn entry_match_semantics() {
        let mk = |proto: &str, target: &str| GroupEntry {
            owner: SELF.into(),
            proto: proto.into(),
            target: target.into(),
            usage_ttl_secs: 0,
            share_ttl_secs: 0,
            registered_at: 0,
            share_expires_at: 0,
        };
        assert!(entry_matches(&mk("/p/tcp/1.0.0", "h:1"), "/p/tcp/1.0.0", "h:1"));
        assert!(entry_matches(&mk("*", "*"), "/p/x/1.0.0", "any"));
        assert!(entry_matches(&mk("*", "127.0.0.1:*"), "/p/tcp/1.0.0", "127.0.0.1:9000"));
        assert!(!entry_matches(&mk("/p/tcp/1.0.0", "h:1"), "/p/udp/1.0.0", "h:1"), "proto 不匹配");
        assert!(!entry_matches(&mk("/p/tcp/1.0.0", "h:1"), "/p/tcp/1.0.0", "h:2"), "target 不匹配");
        assert!(
            !entry_matches(&mk("/p/tcp/1.0.0", "a:*"), "/p/tcp/1.0.0", "b:1"),
            "通配前缀不命中"
        );
    }
}

