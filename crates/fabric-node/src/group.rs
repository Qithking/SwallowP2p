//! 虚拟房间分组域（PF v1.4 4.7）：组权限池（目录）与组协调协议 `/peercap/group/1.0.0`。
//!
//! 红线划界（4.7.1）：本模块交付的是**机制层**——组凭据认证（复用 4.6 连接认证，口令含
//! 角色位）、成员表与组权限池**目录**、组协调协议（推拉结合 + 单调 revision）；房间业务
//! 语义（业务世代、配额、逐次确认、业务成员资格策略）仍属上层注入。
//!
//! 权威准入在登记方 Gate（allow.toml）：G 仅为目录，不一致以 Gate 为准、默认拒绝兜底
//! （4.7.3）；组内流量点对点直达不经 G 中转（4.7.2）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use tokio_util::compat::FuturesAsyncReadCompatExt;

use fabric_convert::prelude::{Frame, FrameKind, SessionIo};

use crate::auth::{short_id_from_lp, short_id_of};
use crate::config::NodeConfig;

/// 组协调协议名（附录B 登记；PF v1.4 4.7.3）
pub const GROUP_PROTO: &str = "/peercap/group/1.0.0";

/// 错误码（附录B GROUP- 段位）
/// 组凭据/角色非法：非成员操作、管理员动作越权、目标成员不存在
pub const GROUP_ERR_BAD_ROLE: &str = "GROUP-001";
/// 池写校验失败：非 owner 写入（成员只能登记/撤销自己的条目，4.7.3）
pub const GROUP_ERR_NOT_OWNER: &str = "GROUP-002";
/// 信封/协议违规：信封非法、op 不识别、解析失败
pub const GROUP_ERR_BAD_ENVELOPE: &str = "GROUP-003";

/// 组成员角色位（4.7.1：组口令含角色位，首版单个共享组口令 + 管理员轮换）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GroupRole {
    #[serde(rename = "admin")]
    Admin,
    #[serde(rename = "member")]
    Member,
}

/// 成员表条目（4.7.3：短 id / 完整 PeerId / 角色位 / 加入时间；成员永不自动移除）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupMember {
    /// 完整 PeerId（libp2p 文本形态）
    pub peer_id: String,
    /// 短 id（SHA-256 前 16 hex，4.6.1）
    pub short_id: String,
    pub role: GroupRole,
    /// 加入时间（Unix 秒）
    pub joined_at: u64,
}

/// 组权限池条目（4.7.3：owner（登记方 PeerId）× proto × target × 双有效期（7.4））
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupEntry {
    /// 登记方完整 PeerId（目录键之一；对全组开放）
    pub owner: String,
    /// 协议名（全名或 *，与 allow.toml 条目口径一致）
    pub proto: String,
    /// 目标（host:port / 路径 / *，语义与 allow.toml 条目一致）
    pub target: String,
    /// 使用有效期秒数（7.4：按墙钟自该端首次使用起，执行在登记方 Gate；0 = 不过期）
    #[serde(default)]
    pub usage_ttl_secs: u64,
    /// 共享有效期秒数（7.4：自开放（登记）起算，G 与登记方双定时器冗余；0 = 不过期）
    #[serde(default)]
    pub share_ttl_secs: u64,
    /// 登记时间（Unix 秒）
    pub registered_at: u64,
    /// 共享有效期到期时刻（Unix 秒；0 = 永不过期 = registered_at + share_ttl）
    pub share_expires_at: u64,
}

/// group_pool.toml 落盘结构（0600；revision + 成员表 + 权限池整体持久化，G 重启恢复）
#[derive(Debug, Default, Serialize, Deserialize)]
struct GroupPoolFile {
    revision: u64,
    #[serde(rename = "member", default, skip_serializing_if = "Vec::is_empty")]
    members: Vec<GroupMember>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    entry: Vec<GroupEntry>,
}

/// 使用事件（4.7.5 / 7.4：登记方上报"谁用了我的资源、用了多少"；批次① 内存汇聚，批次④ 落 usage/ 日志）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupUsageEvent {
    /// 资源登记方完整 PeerId
    pub owner: String,
    /// 消费端完整 PeerId
    pub consumer: String,
    pub proto: String,
    pub target: String,
    /// 本次事件字节数
    pub bytes: u64,
    /// 本次事件时长秒数
    pub secs: u64,
    /// 事件时刻（Unix 秒）
    pub last_at: u64,
}

/// 组视图聚合值（统计最小集：次数 / 累计字节 / 累计时长 / 最近一次时间，4.7.5）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GroupUsageAgg {
    pub owner: String,
    pub consumer: String,
    pub proto: String,
    pub target: String,
    pub count: u64,
    pub bytes: u64,
    pub secs: u64,
    pub last_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct UsageKey {
    owner: String,
    consumer: String,
    proto: String,
    target: String,
}

/// 成员端本地快照缓存（4.7.3：入组/重连 AUTH 后拉全量快照；notify 携带 revision 触发落后补拉；
/// FFI ffi_group_local_view 载荷，FR-BIND-08）
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct LocalSnapshot {
    pub revision: u64,
    /// G 节点地址（多址 /p2p/ 形态，供补拉）
    pub g_addr: Option<String>,
    pub members: Vec<GroupMember>,
    pub entries: Vec<GroupEntry>,
}

/// 池操作错误（错误码映射 GROUP- 段位）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupError {
    /// GROUP-001 组凭据/角色非法
    BadRole,
    /// GROUP-002 非 owner 写入
    NotOwner,
}

impl GroupError {
    pub fn code(&self) -> &'static str {
        match self {
            GroupError::BadRole => GROUP_ERR_BAD_ROLE,
            GroupError::NotOwner => GROUP_ERR_NOT_OWNER,
        }
    }
}

/// 组状态（G 角色持池与成员表；成员角色持本地快照缓存）
pub struct GroupState {
    /// true = 本节点以 G（分组角色）运行（4.7.1）；false = 成员节点（仅本地快照缓存）
    pub(crate) enabled: bool,
    /// 本节点完整 PeerId（创建者 = 管理员，成员表首条）
    own_peer_id: String,
    /// group_pool.toml 路径（0600）
    path: PathBuf,
    /// 单调递增 revision（任何成员表/池变更 +1，4.7.3）
    revision: AtomicU64,
    members: Mutex<Vec<GroupMember>>,
    entries: Mutex<Vec<GroupEntry>>,
    /// 组视图使用聚合（内存；批次④ 落 ~/.fabric/usage/）
    usage: Mutex<HashMap<UsageKey, GroupUsageAgg>>,
    /// 成员端本地快照缓存（notify 补拉基准）
    local: Mutex<LocalSnapshot>,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 组子流等待窗口（读帧/响应/补拉统一；与 auth AUTH_WAIT 同量级）
pub(crate) const GROUP_WAIT: Duration = Duration::from_secs(10);

/// 敏感文件权限（0600；与 tokens.toml/grants.toml 同口径）；
/// 非 unix 平台无 POSIX 权限位，跳过（对齐 config::restrict_sensitive_permissions 口径）
fn restrict(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}

impl GroupState {
    /// 构造：G 角色（enabled=true）加载持久化池或新建（自身 = 管理员成员首条）；
    /// 成员角色（enabled=false）仅持有空本地缓存。
    pub fn new(cfg: &NodeConfig, own_peer_id: &libp2p::PeerId) -> Self {
        let enabled = cfg.group.enabled;
        let path = cfg.group_pool_file();
        let own = own_peer_id.to_string();
        let own_short = short_id_from_lp(own_peer_id);
        let mut revision = 0u64;
        let mut members = Vec::new();
        let mut entries = Vec::new();
        if enabled {
            // G 重启恢复：按持久化恢复（4.7.3）；成员表持久化保证条目 owner 一致性
            if let Ok(text) = std::fs::read_to_string(&path) {
                if let Ok(file) = toml::from_str::<GroupPoolFile>(&text) {
                    revision = file.revision;
                    members = file.members;
                    entries = file.entry;
                }
            }
            // 管理员（创建者）必须恒在成员表首条（含重启恢复后自愈）
            if !members.iter().any(|m| m.peer_id == own) {
                members.insert(
                    0,
                    GroupMember {
                        peer_id: own.clone(),
                        short_id: own_short,
                        role: GroupRole::Admin,
                        joined_at: now_secs(),
                    },
                );
            }
        }
        Self {
            enabled,
            own_peer_id: own,
            path,
            revision: AtomicU64::new(revision),
            members: Mutex::new(members),
            entries: Mutex::new(entries),
            usage: Mutex::new(HashMap::new()),
            local: Mutex::new(LocalSnapshot::default()),
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// 本节点完整 PeerId 文本（管理员身份）
    pub fn own_peer_id(&self) -> &str {
        &self.own_peer_id
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::SeqCst)
    }

    fn bump_revision(&self) -> u64 {
        self.revision.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// 成员表（快照）
    pub fn members(&self) -> Vec<GroupMember> {
        self.members.lock().unwrap().clone()
    }

    /// 权限池条目（快照）
    pub fn entries(&self) -> Vec<GroupEntry> {
        self.entries.lock().unwrap().clone()
    }

    /// 查成员（按完整 PeerId）
    pub fn member(&self, peer_id: &str) -> Option<GroupMember> {
        self.members
            .lock()
            .unwrap()
            .iter()
            .find(|m| m.peer_id == peer_id)
            .cloned()
    }

    /// 查成员（按短 id；remove 动作信封以短 id 指定目标，4.6.1 口径）
    pub fn find_by_short(&self, short_id: &str) -> Option<GroupMember> {
        self.members
            .lock()
            .unwrap()
            .iter()
            .find(|m| m.short_id == short_id)
            .cloned()
    }

    /// 保存（0600；G 角色）
    fn save(&self, revision: u64, members: &[GroupMember], entries: &[GroupEntry]) {
        let file = GroupPoolFile {
            revision,
            members: members.to_vec(),
            entry: entries.to_vec(),
        };
        if let Ok(text) = toml::to_string_pretty(&file) {
            if let Some(dir) = self.path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if std::fs::write(&self.path, text).is_ok() {
                restrict(&self.path);
            }
        }
    }

    // ---------- 写操作（G 角色；来源即 owner 的池写校验在协议层，此处 API 以入参 owner 承载） ----------

    /// 登记/更新条目（4.7.3：同 owner×proto×target 幂等覆盖更新；share_ttl 自登记起算）
    pub fn register(
        &self,
        owner: &str,
        proto: &str,
        target: &str,
        usage_ttl_secs: u64,
        share_ttl_secs: u64,
    ) -> Result<u64, GroupError> {
        if !self.enabled {
            return Err(GroupError::BadRole);
        }
        let now = now_secs();
        let share_expires_at = if share_ttl_secs > 0 {
            now + share_ttl_secs
        } else {
            0
        };
        let mut entries = self.entries.lock().unwrap();
        // 幂等覆盖：同 owner×proto×target 重复登记 = 覆盖更新（重新起算共享有效期）
        if let Some(e) = entries
            .iter_mut()
            .find(|e| e.owner == owner && e.proto == proto && e.target == target)
        {
            e.usage_ttl_secs = usage_ttl_secs;
            e.share_ttl_secs = share_ttl_secs;
            e.registered_at = now;
            e.share_expires_at = share_expires_at;
        } else {
            entries.push(GroupEntry {
                owner: owner.to_string(),
                proto: proto.to_string(),
                target: target.to_string(),
                usage_ttl_secs,
                share_ttl_secs,
                registered_at: now,
                share_expires_at,
            });
        }
        let rev = self.bump_revision();
        self.save(rev, &self.members(), &entries);
        Ok(rev)
    }

    /// 撤销自己的条目（不存在 = 幂等成功、无变更不增 revision）
    pub fn revoke(&self, owner: &str, proto: &str, target: &str) -> Result<Option<u64>, GroupError> {
        if !self.enabled {
            return Err(GroupError::BadRole);
        }
        let mut entries = self.entries.lock().unwrap();
        let before = entries.len();
        entries.retain(|e| !(e.owner == owner && e.proto == proto && e.target == target));
        if entries.len() == before {
            return Ok(None);
        }
        let rev = self.bump_revision();
        self.save(rev, &self.members(), &entries);
        Ok(Some(rev))
    }

    /// 成员自愿退出（4.7.4：条目整批回收 + 成员表除名；非成员 = GROUP-001；管理员不可退出）
    pub fn leave(&self, peer_id: &str) -> Result<Option<u64>, GroupError> {
        if !self.enabled {
            return Err(GroupError::BadRole);
        }
        let mut members = self.members.lock().unwrap();
        let is_admin = members
            .iter()
            .any(|m| m.peer_id == peer_id && m.role == GroupRole::Admin);
        if is_admin {
            return Err(GroupError::BadRole);
        }
        let before = members.len();
        members.retain(|m| m.peer_id != peer_id);
        if members.len() == before {
            return Err(GroupError::BadRole); // 非成员操作
        }
        drop(members);
        let mut entries = self.entries.lock().unwrap();
        entries.retain(|e| e.owner != peer_id); // 条目整批回收
        let rev = self.bump_revision();
        self.save(rev, &self.members(), &entries);
        Ok(Some(rev))
    }

    /// 管理员移除成员（4.7.4：条目整批回收 + 成员表除名；越权/目标非法 = GROUP-001）
    pub fn remove_member(&self, target_peer_id: &str) -> Result<Option<u64>, GroupError> {
        if !self.enabled {
            return Err(GroupError::BadRole);
        }
        if target_peer_id == self.own_peer_id {
            return Err(GroupError::BadRole); // 管理员不可被移除
        }
        let mut members = self.members.lock().unwrap();
        let before = members.len();
        members.retain(|m| m.peer_id != target_peer_id);
        if members.len() == before {
            return Err(GroupError::BadRole); // 目标非成员
        }
        drop(members);
        let mut entries = self.entries.lock().unwrap();
        entries.retain(|e| e.owner != target_peer_id); // 条目整批回收
        let rev = self.bump_revision();
        self.save(rev, &self.members(), &entries);
        Ok(Some(rev))
    }

    /// 入组登记（4.7.2：组口令验证通过后进入成员表；重复入组（重连）幂等无变更）
    /// 返回是否发生成员表变更（变更时调用方负责推送 notify）
    pub fn on_verified(&self, peer_id: &str, role: GroupRole) -> bool {
        if !self.enabled {
            return false;
        }
        let short = crate::auth::short_id_of(peer_id).unwrap_or_default();
        let mut members = self.members.lock().unwrap();
        if members.iter().any(|m| m.peer_id == peer_id) {
            return false; // 重连幂等
        }
        members.push(GroupMember {
            peer_id: peer_id.to_string(),
            short_id: short,
            role,
            joined_at: now_secs(),
        });
        drop(members);
        let rev = self.bump_revision();
        self.save(rev, &self.members(), &self.entries());
        true
    }

    /// 共享有效期到期回收（7.4：share_expires_at ∈ (0, now] 的条目下线；
    /// G 侧定时器，与登记方定时器互为冗余；返回是否发生回收变更）
    pub fn sweep_share_expired(&self, now: u64) -> Option<u64> {
        if !self.enabled {
            return None;
        }
        let mut entries = self.entries.lock().unwrap();
        let before = entries.len();
        entries.retain(|e| e.share_expires_at == 0 || e.share_expires_at > now);
        if entries.len() == before {
            return None;
        }
        let rev = self.bump_revision();
        self.save(rev, &self.members(), &entries);
        Some(rev)
    }

    // ---------- 读操作 ----------

    /// 全量快照（成员表 + 权限池 + revision；4.7.3）
    pub fn snapshot(&self) -> (u64, Vec<GroupMember>, Vec<GroupEntry>) {
        (
            self.revision(),
            self.members(),
            self.entries(),
        )
    }

    /// use 目标解析（4.7.5）：按 proto/target 匹配池条目，返回登记方短 id（地址由 node 层
    /// 经 known_peers 填充）；owner 过滤按短 id 比对成员表。
    pub fn lookup_use(
        &self,
        proto: &str,
        target: &str,
        owner_filter_short: Option<&str>,
    ) -> Vec<GroupEntry> {
        let entries = self.entries.lock().unwrap();
        let members = self.members.lock().unwrap();
        entries
            .iter()
            .filter(|e| {
                // proto：条目 * 或精确匹配；target：条目 * 或精确匹配
                (e.proto == "*" || e.proto == proto) && (e.target == "*" || e.target == target)
            })
            .filter(|e| match owner_filter_short {
                Some(short) => members
                    .iter()
                    .any(|m| m.peer_id == e.owner && m.short_id == short),
                None => true,
            })
            .cloned()
            .collect()
    }

    /// 使用事件上报（4.7.5：登记方上报 → 汇聚组视图；非成员 = GROUP-001）
    pub fn report_usage(&self, reporter: &str, events: &[GroupUsageEvent]) -> Result<usize, GroupError> {
        if !self.enabled {
            return Err(GroupError::BadRole);
        }
        // 上报方必须是成员（登记方本人）；事件 consumer 任意（组视图按 key 聚合）
        if self.member(reporter).is_none() {
            return Err(GroupError::BadRole);
        }
        let mut usage = self.usage.lock().unwrap();
        for ev in events {
            let key = UsageKey {
                owner: ev.owner.clone(),
                consumer: ev.consumer.clone(),
                proto: ev.proto.clone(),
                target: ev.target.clone(),
            };
            let agg = usage.entry(key).or_insert_with(|| GroupUsageAgg {
                owner: ev.owner.clone(),
                consumer: ev.consumer.clone(),
                proto: ev.proto.clone(),
                target: ev.target.clone(),
                count: 0,
                bytes: 0,
                secs: 0,
                last_at: 0,
            });
            agg.count += 1;
            agg.bytes += ev.bytes;
            agg.secs += ev.secs;
            agg.last_at = agg.last_at.max(ev.last_at);
        }
        Ok(events.len())
    }

    /// 组视图聚合（4.7.5 统计最小集）
    pub fn usage_view(&self) -> Vec<GroupUsageAgg> {
        let mut v: Vec<GroupUsageAgg> = self.usage.lock().unwrap().values().cloned().collect();
        v.sort_by(|a, b| (&a.owner, &a.consumer, &a.proto, &a.target).cmp(&(
            &b.owner, &b.consumer, &b.proto, &b.target,
        )));
        v
    }

    // ---------- 成员端本地缓存（推拉结合的"拉"侧基准） ----------

    /// 更新成员端本地快照缓存（snapshot 拉取成功后）
    pub fn set_local_snapshot(&self, snap: LocalSnapshot) {
        *self.local.lock().unwrap() = snap;
    }

    pub fn local_snapshot(&self) -> LocalSnapshot {
        self.local.lock().unwrap().clone()
    }

    /// notify 触发：远端 revision 是否领先本地缓存（领先 = 需要补拉）
    pub fn local_stale(&self, remote_revision: u64) -> bool {
        remote_revision > self.local.lock().unwrap().revision
    }
}

// ==================== 4.7.3 组协调协议 `/peercap/group/1.0.0` ====================
// 请求-响应单帧（META + JSON，与 4.6 auth 信封同构）；推送 = G 主动开子流单帧 notify。
// 池写校验（4.7.3）：G 校验写操作来源 PeerId 与条目 owner 一致，不一致拒绝（GROUP-002）。

/// 协议请求信封（成员 → G；owner 为自报登记方 PeerId，G 校验须与连接对端一致防伪造）
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum GroupRequest {
    /// 登记/更新条目（同 owner×proto×target 幂等覆盖；双有效期 7.4 口径，0 = 不过期）
    #[serde(rename = "register")]
    Register {
        owner: String,
        proto: String,
        target: String,
        #[serde(default)]
        usage_ttl_secs: u64,
        #[serde(default)]
        share_ttl_secs: u64,
    },
    /// 撤销自己的条目（不存在 = 幂等成功无变更）
    #[serde(rename = "revoke")]
    Revoke { owner: String, proto: String, target: String },
    /// 自愿退出（条目整批回收）
    #[serde(rename = "leave")]
    Leave,
    /// 移除成员（管理员动作；目标以短 id 指定）
    #[serde(rename = "remove")]
    Remove { short_id: String },
    /// 全量快照（成员表 + 权限池 + revision）
    #[serde(rename = "snapshot")]
    Snapshot,
    /// 解析登记方（短 id + 可达地址；仅元数据，4.7.5）
    #[serde(rename = "use")]
    Use {
        proto: String,
        target: String,
        #[serde(default)]
        owner: Option<String>,
    },
    /// 使用事件上报（登记方 → G，汇聚组视图，4.7.5）
    #[serde(rename = "usage")]
    Usage { events: Vec<GroupUsageEvent> },
}

/// use 响应目标（登记方短 id + 可达地址；离线 = 空，成员拨号失败按 4.2 relay 密文回退）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UseTarget {
    pub owner: String,
    pub addrs: Vec<String>,
}

/// 协议响应信封（G → 成员；revision 恒随响应，成员可随时比对触发补拉）
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct GroupResponse {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub members: Option<Vec<GroupMember>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entries: Option<Vec<GroupEntry>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub targets: Option<Vec<UseTarget>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted: Option<usize>,
}

/// 变更推送帧（G → 在线成员，携带当前 revision；成员落后即补拉）
#[derive(Debug, Serialize, Deserialize)]
pub struct GroupNotify {
    pub op: String,
    pub revision: u64,
}

fn ok_resp(revision: u64) -> GroupResponse {
    GroupResponse {
        ok: true,
        error: None,
        revision: Some(revision),
        ..Default::default()
    }
}

fn err_resp(code: &str) -> GroupResponse {
    GroupResponse {
        ok: false,
        error: Some(code.to_string()),
        ..Default::default()
    }
}

async fn send_group_error(io: &mut SessionIo, code: &str) {
    if let Ok(payload) = serde_json::to_vec(&err_resp(code)) {
        if let Ok(f) = Frame::new(FrameKind::Meta, 0, payload) {
            let _ = io.writer.send(f).await;
        }
    }
}

/// 入站处理（spawn_accept GROUP_PROTO 分支；G 与成员共用 accept，按 op 分流）：
/// 前置 4.6 已验证 → op=notify 走成员补拉；其余请求仅 G（池权威）处理。
pub(crate) async fn handle_group_inbound(
    node: Arc<crate::node::FabricNode>,
    lp_peer: libp2p::PeerId,
    stream: libp2p::Stream,
) {
    let peer = lp_peer.to_string();
    let mut io = SessionIo::new(Box::new(stream.compat()));
    // 组子流仅面向已过口令验证的邻居（4.7.2：入组 = 连接认证；未验证业务子流直接关闭）
    if !node.auth.verified.is_verified(&peer) {
        tracing::debug!(peer = %peer, "未验证连接拒开组子流");
        return;
    }
    let frame = match tokio::time::timeout(GROUP_WAIT, io.reader.next()).await {
        Ok(Some(Ok(f))) => f,
        _ => return, // 流异常/超时：静默关闭子流
    };
    if frame.kind != FrameKind::Meta {
        send_group_error(&mut io, GROUP_ERR_BAD_ENVELOPE).await;
        return;
    }
    let value: serde_json::Value = match serde_json::from_slice(&frame.payload) {
        Ok(v) => v,
        Err(_) => {
            send_group_error(&mut io, GROUP_ERR_BAD_ENVELOPE).await; // GROUP-003 信封违规
            return;
        }
    };
    let op = value.get("op").and_then(|v| v.as_str()).unwrap_or("");
    if op == "notify" {
        // 推送帧：成员比对 revision 落后补拉；G 是权威，收 notify 视为协议异常忽略
        handle_notify_frame(&node, &value);
        return;
    }
    if !node.group.enabled() {
        // 成员节点不是池权威：请求类动作一律 GROUP-003（成员间无池写语义）
        send_group_error(&mut io, GROUP_ERR_BAD_ENVELOPE).await;
        return;
    }
    let req: GroupRequest = match serde_json::from_value(value) {
        Ok(r) => r,
        Err(_) => {
            send_group_error(&mut io, GROUP_ERR_BAD_ENVELOPE).await;
            return;
        }
    };
    let resp = dispatch(&node, &peer, req);
    if let Ok(payload) = serde_json::to_vec(&resp) {
        if let Ok(f) = Frame::new(FrameKind::Meta, 0, payload) {
            let _ = io.writer.send(f).await; // 单帧响应后 EOF 收尾（auth 同口径）
        }
    }
}

/// G 侧动作分发（4.7.3 动作集；成员校验（GROUP-001）先于 owner 校验（GROUP-002））
fn dispatch(node: &Arc<crate::node::FabricNode>, peer: &str, req: GroupRequest) -> GroupResponse {
    let g = &node.group;
    match req {
        GroupRequest::Register { owner, proto, target, usage_ttl_secs, share_ttl_secs } => {
            if g.member(peer).is_none() {
                return err_resp(GROUP_ERR_BAD_ROLE);
            }
            if owner != peer {
                // 非 owner 写入（成员只能登记自己的条目，4.7.3 池写校验）
                return err_resp(GROUP_ERR_NOT_OWNER);
            }
            match g.register(&owner, &proto, &target, usage_ttl_secs, share_ttl_secs) {
                Ok(rev) => {
                    group_push_notify(node);
                    ok_resp(rev)
                }
                Err(e) => err_resp(e.code()),
            }
        }
        GroupRequest::Revoke { owner, proto, target } => {
            if g.member(peer).is_none() {
                return err_resp(GROUP_ERR_BAD_ROLE);
            }
            if owner != peer {
                return err_resp(GROUP_ERR_NOT_OWNER);
            }
            match g.revoke(&owner, &proto, &target) {
                Ok(Some(rev)) => {
                    group_push_notify(node);
                    ok_resp(rev)
                }
                Ok(None) => ok_resp(g.revision()), // 幂等：条目不存在无变更
                Err(e) => err_resp(e.code()),
            }
        }
        GroupRequest::Leave => match g.leave(peer) {
            Ok(Some(rev)) => {
                group_push_notify(node);
                ok_resp(rev)
            }
            Ok(None) => ok_resp(g.revision()),
            Err(e) => err_resp(e.code()),
        },
        GroupRequest::Remove { short_id } => match g.member(peer) {
            // 管理员动作（4.7.4）；来源须为管理员，目标须在成员表
            Some(m) if m.role == GroupRole::Admin => match g.find_by_short(&short_id) {
                Some(target) => match g.remove_member(&target.peer_id) {
                    Ok(Some(rev)) => {
                        group_push_notify(node);
                        ok_resp(rev)
                    }
                    Ok(None) => ok_resp(g.revision()),
                    Err(e) => err_resp(e.code()),
                },
                None => err_resp(GROUP_ERR_BAD_ROLE),
            },
            _ => err_resp(GROUP_ERR_BAD_ROLE), // 非管理员越权 / 来源非成员
        },
        GroupRequest::Snapshot => {
            if g.member(peer).is_none() {
                return err_resp(GROUP_ERR_BAD_ROLE); // 快照仅对成员开放
            }
            let (rev, members, entries) = g.snapshot();
            GroupResponse {
                ok: true,
                error: None,
                revision: Some(rev),
                members: Some(members),
                entries: Some(entries),
                targets: None,
                accepted: None,
            }
        }
        GroupRequest::Use { proto, target, owner } => {
            if g.member(peer).is_none() {
                return err_resp(GROUP_ERR_BAD_ROLE);
            }
            let known = node.known_peers();
            let targets: Vec<UseTarget> = g
                .lookup_use(&proto, &target, owner.as_deref())
                .into_iter()
                .map(|e| UseTarget {
                    owner: short_id_of(&e.owner).unwrap_or_default(),
                    addrs: known.get(&e.owner).cloned().unwrap_or_default(),
                })
                .collect();
            GroupResponse {
                ok: true,
                error: None,
                revision: Some(g.revision()),
                members: None,
                entries: None,
                targets: Some(targets),
                accepted: None,
            }
        }
        GroupRequest::Usage { events } => match g.report_usage(peer, &events) {
            Ok(n) => GroupResponse {
                ok: true,
                error: None,
                revision: Some(g.revision()),
                members: None,
                entries: None,
                targets: None,
                accepted: Some(n),
            },
            Err(e) => err_resp(e.code()),
        },
    }
}

/// 推送帧处理（4.7.3 推拉结合的"拉"侧补偿）：远端 revision 领先本地缓存 → 补拉快照
fn handle_notify_frame(node: &Arc<crate::node::FabricNode>, value: &serde_json::Value) {
    let Ok(notify) = serde_json::from_value::<GroupNotify>(value.clone()) else {
        return;
    };
    if !node.group.local_stale(notify.revision) {
        return; // 缓存仍最新
    }
    // 补拉地址取本地缓存（首次入组由上层主动拉快照建立基准）
    let Some(g_addr) = node.group.local_snapshot().g_addr else {
        return;
    };
    let node = node.clone();
    tokio::spawn(async move {
        match group_snapshot(&node, &g_addr).await {
            Ok(snap) => tracing::info!(revision = snap.revision, "组快照落后补拉完成"),
            Err(e) => tracing::debug!(err = %e, "组快照补拉失败（下次推送再触发）"),
        }
    });
}

/// 变更推送（4.7.3：成员表/池任何变更即时推送在线成员；失败静默——revision 补拉兜底）
pub(crate) fn group_push_notify(node: &crate::node::FabricNode) {
    if !node.group.enabled() {
        return;
    }
    let revision = node.group.revision();
    let own = node.group.own_peer_id().to_string();
    let online: Vec<libp2p::PeerId> = node
        .group
        .members()
        .into_iter()
        .filter(|m| m.peer_id != own && node.auth.verified.is_verified(&m.peer_id))
        .filter_map(|m| m.peer_id.parse().ok())
        .collect();
    for peer in online {
        // Control 为可克隆句柄，克隆后移交任务（避免依赖节点 Arc）
        let control = node.control.clone();
        tokio::spawn(async move {
            let proto = libp2p::StreamProtocol::try_from_owned(GROUP_PROTO.to_string())
                .expect("组协议名合法");
            match crate::runtime::open_stream_with_retry(&control, peer, proto, GROUP_WAIT).await {
                Ok(stream) => {
                    let mut io = SessionIo::new(Box::new(stream.compat()));
                    if let Ok(payload) = serde_json::to_vec(&GroupNotify { op: "notify".into(), revision }) {
                        if let Ok(f) = Frame::new(FrameKind::Meta, 0, payload) {
                            let _ = io.writer.send(f).await;
                        }
                    }
                    // 单帧推送后 drop 收尾（EOF）；成员补拉兜底
                }
                Err(e) => tracing::debug!(peer = %peer, err = %e, "组变更推送失败（revision 补拉兜底）"),
            }
        });
    }
}

/// 共享有效期到期回收定时器（7.4：G 侧本地回收，与登记方定时器互为冗余；批次③ 落登记方侧）
pub(crate) fn spawn_group_share_sweeper(node: Arc<crate::node::FabricNode>) {
    if !node.group.enabled() {
        return;
    }
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(30));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            if node.group.sweep_share_expired(now_secs()).is_some() {
                group_push_notify(&node);
            }
        }
    });
}

// ---------- 客户端 API（成员侧动作发起；与 auth 客户端同构：open_stream → META 单帧 → 读响应） ----------

/// 原始请求信封发送（公开：上层可发任意 GroupRequest，如伪造 owner 校验 / 协议联调）
pub async fn group_request(
    node: &crate::node::FabricNode,
    addr: &str,
    req: &GroupRequest,
) -> Result<GroupResponse, String> {
    let mut framed = node
        .open_stream(addr, GROUP_PROTO, GROUP_WAIT)
        .await
        .map_err(|e| format!("组子流打开失败: {e}"))?;
    let payload = serde_json::to_vec(req).map_err(|e| format!("group 请求编码失败: {e}"))?;
    framed
        .send(Frame::new(FrameKind::Meta, 0, payload).map_err(|e| e.to_string())?)
        .await
        .map_err(|e| format!("group 请求发送失败: {e}"))?;
    let frame = tokio::time::timeout(GROUP_WAIT, framed.next())
        .await
        .map_err(|_| "等待组响应超时".to_string())?;
    match frame {
        None => Err("对端关闭组子流".into()),
        Some(Err(e)) => Err(format!("组子流读取失败: {e}")),
        Some(Ok(f)) if f.kind == FrameKind::Meta => serde_json::from_slice(&f.payload)
            .map_err(|e| format!("组响应解析失败: {e}")),
        Some(Ok(_)) => Err("组响应帧非法".into()),
    }
}

fn require_ok(resp: GroupResponse) -> Result<GroupResponse, String> {
    if resp.ok {
        Ok(resp)
    } else {
        Err(resp
            .error
            .unwrap_or_else(|| GROUP_ERR_BAD_ENVELOPE.to_string()))
    }
}

/// 拉全量快照并更新成员端本地缓存（4.7.3：入组/重连 AUTH 后必拉，作为 notify 补拉基准）
pub async fn group_snapshot(node: &crate::node::FabricNode, addr: &str) -> Result<LocalSnapshot, String> {
    let resp = require_ok(group_request(node, addr, &GroupRequest::Snapshot).await?)?;
    let snap = LocalSnapshot {
        revision: resp.revision.unwrap_or(0),
        g_addr: Some(addr.to_string()),
        members: resp.members.unwrap_or_default(),
        entries: resp.entries.unwrap_or_default(),
    };
    node.group.set_local_snapshot(snap.clone());
    Ok(snap)
}

/// 登记/更新条目（owner 自报 = 本端完整 PeerId；伪造 owner 经 GROUP-002 拒绝）
pub async fn group_register(
    node: &crate::node::FabricNode,
    addr: &str,
    proto: &str,
    target: &str,
    usage_ttl_secs: u64,
    share_ttl_secs: u64,
) -> Result<u64, String> {
    let resp = require_ok(
        group_request(
            node,
            addr,
            &GroupRequest::Register {
                owner: node.peer_id(),
                proto: proto.to_string(),
                target: target.to_string(),
                usage_ttl_secs,
                share_ttl_secs,
            },
        )
        .await?,
    )?;
    Ok(resp.revision.unwrap_or(0))
}

/// 撤销自己的条目
pub async fn group_revoke(
    node: &crate::node::FabricNode,
    addr: &str,
    proto: &str,
    target: &str,
) -> Result<u64, String> {
    let resp = require_ok(
        group_request(
            node,
            addr,
            &GroupRequest::Revoke {
                owner: node.peer_id(),
                proto: proto.to_string(),
                target: target.to_string(),
            },
        )
        .await?,
    )?;
    Ok(resp.revision.unwrap_or(0))
}

/// 自愿退出（条目整批回收）
pub async fn group_leave(node: &crate::node::FabricNode, addr: &str) -> Result<u64, String> {
    let resp = require_ok(group_request(node, addr, &GroupRequest::Leave).await?)?;
    Ok(resp.revision.unwrap_or(0))
}

/// 移除成员（管理员动作；目标以短 id 指定）
pub async fn group_remove(
    node: &crate::node::FabricNode,
    addr: &str,
    target_short_id: &str,
) -> Result<u64, String> {
    let resp = require_ok(
        group_request(node, addr, &GroupRequest::Remove { short_id: target_short_id.to_string() })
            .await?,
    )?;
    Ok(resp.revision.unwrap_or(0))
}

/// 解析登记方（短 id + 可达地址）
pub async fn group_use(
    node: &crate::node::FabricNode,
    addr: &str,
    proto: &str,
    target: &str,
    owner_filter: Option<&str>,
) -> Result<Vec<UseTarget>, String> {
    let resp = require_ok(
        group_request(
            node,
            addr,
            &GroupRequest::Use {
                proto: proto.to_string(),
                target: target.to_string(),
                owner: owner_filter.map(|s| s.to_string()),
            },
        )
        .await?,
    )?;
    Ok(resp.targets.unwrap_or_default())
}

/// 使用事件上报（登记方 → G）
pub async fn group_usage_report(
    node: &crate::node::FabricNode,
    addr: &str,
    events: Vec<GroupUsageEvent>,
) -> Result<usize, String> {
    let resp = require_ok(group_request(node, addr, &GroupRequest::Usage { events }).await?)?;
    Ok(resp.accepted.unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{short_id_of, TokenStore};
    use crate::config::NodeConfig;

    fn tmp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "fabric-group-test-{}-{tag}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    /// G 节点状态（enabled=true，池文件指向临时目录）
    fn g_state(tag: &str) -> (GroupState, libp2p::PeerId, PathBuf) {
        let dir = tmp_dir(tag);
        let mut cfg = NodeConfig::default();
        cfg.group.enabled = true;
        cfg.group.pool_file = Some(dir.join("group_pool.toml"));
        cfg.auth.tokens_file = Some(dir.join("tokens.toml"));
        let peer = libp2p::PeerId::random();
        (GroupState::new(&cfg, &peer), peer, dir)
    }

    #[test]
    fn register_idempotent_overwrite_and_revision() {
        let (g, admin, _) = g_state("overwrite");
        let admin_txt = admin.to_string();
        let base = g.snapshot().0;
        // 首次登记
        let rev1 = g
            .register(&admin_txt, "/peercap/tcp/1.0.0", "127.0.0.1:8080", 600, 0)
            .unwrap();
        assert_eq!(rev1, base + 1);
        assert_eq!(g.entries().len(), 1);
        // 同 owner×proto×target 重复登记 = 幂等覆盖（条目数不变、TTL 刷新、revision 单调）
        let rev2 = g
            .register(&admin_txt, "/peercap/tcp/1.0.0", "127.0.0.1:8080", 900, 7200)
            .unwrap();
        assert_eq!(rev2, base + 2, "覆盖更新仍单调 revision+1");
        let entries = g.entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].usage_ttl_secs, 900);
        assert_eq!(entries[0].share_ttl_secs, 7200);
        assert!(entries[0].share_expires_at > 0, "share_ttl>0 须落到期时刻");
        // 不同 target 是新条目
        g.register(&admin_txt, "/peercap/tcp/1.0.0", "127.0.0.1:9090", 0, 0)
            .unwrap();
        assert_eq!(g.entries().len(), 2);
    }

    #[test]
    fn revoke_is_owner_scoped_and_idempotent() {
        let (g, admin, _) = g_state("revoke");
        let a = admin.to_string();
        let b = libp2p::PeerId::random().to_string();
        g.on_verified(&b, GroupRole::Member);
        g.register(&b, "/peercap/tcp/1.0.0", "10.0.0.1:80", 0, 0).unwrap();
        // 撤销别人的 owner（池写校验在协议层；API 层 owner 即入参——此处验证撤销 b 条目必须带 b）
        g.register(&a, "/peercap/udp/1.0.0", "10.0.0.2:53", 0, 0).unwrap();
        let cur = g.snapshot().0;
        assert_eq!(g.revoke(&b, "/peercap/tcp/1.0.0", "10.0.0.1:80").unwrap(), Some(cur + 1));
        assert!(g.entries().iter().all(|e| e.proto != "/peercap/tcp/1.0.0"));
        let cur = g.snapshot().0;
        // 不存在条目再撤销 = 幂等 None、不增 revision
        assert_eq!(g.revoke(&b, "/peercap/tcp/1.0.0", "10.0.0.1:80").unwrap(), None);
        assert_eq!(g.snapshot().0, cur);
    }

    #[test]
    fn leave_collects_entries_and_rejects_non_member() {
        let (g, admin, _) = g_state("leave");
        let a = admin.to_string();
        let b = libp2p::PeerId::random().to_string();
        g.on_verified(&b, GroupRole::Member);
        g.register(&b, "/peercap/tcp/1.0.0", "b:80", 0, 0).unwrap();
        g.register(&a, "/peercap/tcp/1.0.0", "a:80", 0, 0).unwrap();
        // 非成员 leave → GROUP-001
        let stranger = libp2p::PeerId::random().to_string();
        assert_eq!(g.leave(&stranger).unwrap_err().code(), GROUP_ERR_BAD_ROLE);
        // 管理员 leave → GROUP-001（管理员不可退出）
        assert_eq!(g.leave(&a).unwrap_err().code(), GROUP_ERR_BAD_ROLE);
        // 成员 leave：条目整批回收 + 成员表除名
        g.leave(&b).unwrap();
        let (rev, members, entries) = g.snapshot();
        assert!(members.iter().all(|m| m.peer_id != b), "成员表须除名");
        assert!(entries.iter().all(|e| e.owner != b), "条目须整批回收");
        assert!(entries.iter().any(|e| e.owner == a), "他人条目不受影响");
        assert_eq!(rev, g.revision());
    }

    #[test]
    fn remove_member_collects_entries() {
        let (g, _admin, _) = g_state("remove");
        let b = libp2p::PeerId::random().to_string();
        g.on_verified(&b, GroupRole::Member);
        g.register(&b, "/peercap/echo/1.0.0", "svc", 0, 0).unwrap();
        // 移除管理员自身 → GROUP-001
        assert_eq!(g.remove_member(g.own_peer_id()).unwrap_err().code(), GROUP_ERR_BAD_ROLE);
        // 非成员 → GROUP-001
        let stranger = libp2p::PeerId::random().to_string();
        assert_eq!(g.remove_member(&stranger).unwrap_err().code(), GROUP_ERR_BAD_ROLE);
        g.remove_member(&b).unwrap();
        assert!(g.member(&b).is_none());
        assert!(g.entries().is_empty(), "被移除成员条目须整批回收");
    }

    #[test]
    fn on_verified_idempotent_and_reconnect() {
        let (g, _, _) = g_state("verified");
        let b = libp2p::PeerId::random().to_string();
        assert!(g.on_verified(&b, GroupRole::Member), "首次入组变更");
        assert!(!g.on_verified(&b, GroupRole::Member), "重连幂等无变更");
        assert_eq!(g.members().len(), 2); // 管理员 + b
        let m = g.member(&b).unwrap();
        assert_eq!(m.role, GroupRole::Member);
        assert_eq!(m.short_id, short_id_of(&b).unwrap());
    }

    #[test]
    fn share_ttl_sweep_expires_entries() {
        let (g, admin, _) = g_state("sweep");
        let a = admin.to_string();
        // share_ttl=0 永不过期；share_ttl=3600 现在不过期；直接注入已到期条目
        g.register(&a, "/peercap/tcp/1.0.0", "live", 0, 0).unwrap();
        g.register(&a, "/peercap/tcp/1.0.0", "future", 0, 3600).unwrap();
        g.register(&a, "/peercap/tcp/1.0.0", "expired", 0, 3600).unwrap();
        let expired_at = now_secs() - 1;
        {
            let mut entries = g.entries.lock().unwrap();
            for e in entries.iter_mut() {
                if e.target == "expired" {
                    e.share_expires_at = expired_at;
                }
            }
        }
        assert!(g.sweep_share_expired(now_secs()).is_some(), "到期条目须回收");
        let targets: Vec<String> = g.entries().into_iter().map(|e| e.target).collect();
        assert!(targets.contains(&"live".to_string()));
        assert!(targets.contains(&"future".to_string()));
        assert!(!targets.contains(&"expired".to_string()));
        // 无到期再 sweep → None（幂等不增 revision）
        let cur = g.revision();
        assert!(g.sweep_share_expired(now_secs()).is_none());
        assert_eq!(g.revision(), cur);
    }

    #[test]
    fn pool_file_persists_and_reloads_0600() {
        let (g, admin, dir) = g_state("persist");
        let b = libp2p::PeerId::random().to_string();
        g.on_verified(&b, GroupRole::Member);
        let rev = g.register(&b, "/peercap/tcp/1.0.0", "1.2.3.4:5", 111, 222).unwrap();
        // 权限须为 0600（unix 权限位断言；Windows 无 POSIX 位跳过）
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("group_pool.toml"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "group_pool.toml 须 0600");
        }
        // 重启恢复（G 重启：同 cfg 重新加载）
        let mut cfg = NodeConfig::default();
        cfg.group.enabled = true;
        cfg.group.pool_file = Some(dir.join("group_pool.toml"));
        let g2 = GroupState::new(&cfg, &admin);
        assert_eq!(g2.revision(), rev, "revision 须恢复");
        assert_eq!(g2.members().len(), 2, "成员表须恢复（含管理员自愈）");
        let e = &g2.entries()[0];
        assert_eq!(e.owner, b);
        assert_eq!(e.usage_ttl_secs, 111);
        assert_eq!(e.share_ttl_secs, 222);
    }

    #[test]
    fn lookup_use_matches_proto_target_and_owner_filter() {
        let (g, admin, _) = g_state("use");
        let a = admin.to_string();
        let b = libp2p::PeerId::random().to_string();
        g.on_verified(&b, GroupRole::Member);
        let b_short = short_id_of(&b).unwrap();
        g.register(&b, "/peercap/tcp/1.0.0", "1.1.1.1:80", 0, 0).unwrap();
        g.register(&a, "/peercap/tcp/1.0.0", "2.2.2.2:80", 0, 0).unwrap();
        g.register(&b, "*", "*", 0, 0).unwrap(); // 全通配条目
        // 精确 + 通配命中
        let hits = g.lookup_use("/peercap/tcp/1.0.0", "1.1.1.1:80", None);
        assert_eq!(hits.len(), 2); // b 精确 + b 全通配
        let hits = g.lookup_use("/peercap/udp/1.0.0", "9.9.9.9:53", None);
        assert_eq!(hits.len(), 1); // 仅全通配
        // owner 短 id 过滤：b 名下命中（精确 + 全通配）= 2
        let hits = g.lookup_use("/peercap/tcp/1.0.0", "1.1.1.1:80", Some(&b_short));
        assert_eq!(hits.len(), 2);
        assert!(hits.iter().all(|e| e.owner == b));
        // owner=a 过滤：仅 a 的精确条目
        let hits = g.lookup_use("/peercap/tcp/1.0.0", "2.2.2.2:80", Some(short_id_of(&a).unwrap().as_str()));
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].owner, a);
    }

    #[test]
    fn usage_report_aggregates_group_view() {
        let (g, admin, _) = g_state("usage");
        let a = admin.to_string();
        let b = libp2p::PeerId::random().to_string();
        g.on_verified(&b, GroupRole::Member);
        // 非成员上报 → GROUP-001
        let stranger = libp2p::PeerId::random().to_string();
        let ev = GroupUsageEvent {
            owner: a.clone(),
            consumer: b.clone(),
            proto: "/peercap/tcp/1.0.0".into(),
            target: "1.1.1.1:80".into(),
            bytes: 10,
            secs: 1,
            last_at: 5,
        };
        assert_eq!(
            g.report_usage(&stranger, std::slice::from_ref(&ev))
                .unwrap_err()
                .code(),
            GROUP_ERR_BAD_ROLE
        );
        // 聚合：count/bytes/secs 累加、last_at 取最大
        g.report_usage(&b, std::slice::from_ref(&ev)).unwrap();
        let mut ev2 = ev.clone();
        ev2.bytes = 32;
        ev2.secs = 9;
        ev2.last_at = 3;
        g.report_usage(&b, &[ev2]).unwrap();
        let view = g.usage_view();
        assert_eq!(view.len(), 1);
        let agg = &view[0];
        assert_eq!(agg.count, 2);
        assert_eq!(agg.bytes, 42);
        assert_eq!(agg.secs, 10);
        assert_eq!(agg.last_at, 5, "last_at 取最大");
        // usage 不改目录 → 不增 revision
        let cur = g.revision();
        g.report_usage(&b, &[ev]).unwrap();
        assert_eq!(g.revision(), cur);
    }

    #[test]
    fn member_role_node_rejects_pool_writes() {
        // 成员节点（enabled=false）不持池：写操作一律 GROUP-001（G 才是池权威）
        let dir = tmp_dir("member-node");
        let mut cfg = NodeConfig::default();
        cfg.group.enabled = false;
        cfg.group.pool_file = Some(dir.join("group_pool.toml"));
        let peer = libp2p::PeerId::random();
        let m = GroupState::new(&cfg, &peer);
        assert!(!m.enabled());
        let p = peer.to_string();
        assert_eq!(
            m.register(&p, "x", "y", 0, 0).unwrap_err().code(),
            GROUP_ERR_BAD_ROLE
        );
        assert_eq!(m.leave(&p).unwrap_err().code(), GROUP_ERR_BAD_ROLE);
    }

    /// 组口令角色位：签发/校验/落盘 roundtrip（4.7.1 复用 4.6 AUTH）
    #[test]
    fn group_token_carries_role_bit() {
        let dir = tmp_dir("token-role");
        let path = dir.join("tokens.toml");
        let mut store = TokenStore::load(&path).unwrap();
        let (_, admin_plain) = store
            .create_group("组管理员", GroupRole::Admin, true, 0, None)
            .unwrap();
        let (_, member_plain) = store
            .create_group("组成员", GroupRole::Member, false, 3600, None)
            .unwrap();
        assert_eq!(store.verify(&admin_plain).unwrap().role, Some(GroupRole::Admin));
        assert_eq!(store.verify(&member_plain).unwrap().role, Some(GroupRole::Member));
        // 普通凭据无角色位
        let (_, plain) = store.create("普通", false, 3600, None).unwrap();
        assert_eq!(store.verify(&plain).unwrap().role, None);
        // 落盘重载后角色位保留
        let store2 = TokenStore::load(&path).unwrap();
        assert_eq!(store2.verify(&member_plain).unwrap().role, Some(GroupRole::Member));
    }

    /// 成员端本地缓存与 notify 落后判定（推拉结合的"拉"侧基准）
    #[test]
    fn local_snapshot_stale_check() {
        let dir = tmp_dir("local-snap");
        let mut cfg = NodeConfig::default();
        cfg.group.enabled = false;
        cfg.group.pool_file = Some(dir.join("group_pool.toml"));
        let peer = libp2p::PeerId::random();
        let m = GroupState::new(&cfg, &peer);
        assert!(m.local_snapshot().g_addr.is_none());
        m.set_local_snapshot(LocalSnapshot {
            revision: 3,
            g_addr: Some("/ip4/127.0.0.1/tcp/1/p2p/x".into()),
            members: vec![],
            entries: vec![],
        });
        assert!(!m.local_stale(3), "同 revision 不落后");
        assert!(m.local_stale(4), "远端领先 = 需补拉");
        assert!(!m.local_stale(2), "远端落后不补拉");
    }
}
