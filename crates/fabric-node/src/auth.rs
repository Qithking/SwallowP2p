//! id+口令连接认证（PF v1.3 4.6）：短 id 派生/校验、口令哈希存储（TTL）、grants 授权来源、
//! 失败限速、握手信封与 verified 连接级状态。
//!
//! 红线划界：本模块只做"连接认证"（对端是否持有合法口令）；资源授权仍归 Gate（PF 7.1）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;
use tokio_util::compat::FuturesAsyncReadCompatExt;

use fabric_convert::error::FabricError;
use fabric_convert::prelude::{
    AllowEntry, AllowFileGate, BudgetVerdict, Frame, FrameKind, Gate, GateDecision,
    SessionIo, StreamRequest,
};

/// auth 协议名（附录B 登记；强制首协议，PF 4.6.2）
pub const AUTH_PROTO: &str = "/peercap/auth/1.0.0";

/// 错误码（PF 4.6.2 / 附录B AUTH- 段位）
pub const AUTH_ERR_BAD_TOKEN: &str = "AUTH-001";
pub const AUTH_ERR_BAD_ENVELOPE: &str = "AUTH-002";
pub const AUTH_ERR_RATE_LIMITED: &str = "AUTH-003";

/// 失败限速参数（PF 4.5：5 次/分钟 → 封 10 分钟）
pub const RATE_LIMIT_MAX: usize = 5;
pub const RATE_LIMIT_WINDOW: Duration = Duration::from_secs(60);
pub const BAN_WINDOW: Duration = Duration::from_secs(600);

// ---------- 4.6.1 短 id ----------

/// 完整 PeerId → 短 id（SHA-256(peer_id.to_bytes()) 前 8 字节 hex，16 字符，确定性导出）
pub fn short_id_from_lp(lp_peer_id: &libp2p::PeerId) -> String {
    let bytes = lp_peer_id.to_bytes();
    let digest = Sha256::digest(&bytes);
    let hex: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    hex
}

/// PeerId 字符串 → 短 id（非法 PeerId 返回 None）
pub fn short_id_of(peer_id: &str) -> Option<String> {
    let lp: libp2p::PeerId = peer_id.parse().ok()?;
    Some(short_id_from_lp(&lp))
}

// ---------- 4.6.2 握手信封（统一帧 META + JSON） ----------

/// 请求：{id: 发起端短 id, token: 口令明文}（明文仅经 Noise 加密子流传输）
/// capabilities（PF v1.7）：发起端 Registry 注册的协议名集，握手时上报对端
/// （旧对端无此字段 → serde default 空集，向后兼容）
/// grant_brief（PF v2.0.1）：发起端面向应答端（peer 精确或 "*" 通配命中）的 allow 条目
/// 授权简报——消费端据此计算对端授权剩余 TTL（旧对端无此字段 → 空集省略，向后兼容）
#[derive(Debug, Serialize, Deserialize)]
pub struct AuthRequest {
    pub id: String,
    pub token: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grant_brief: Vec<GrantBrief>,
}

/// 响应：{ok, error?}（capabilities：应答端协议能力集，双向交换对称完整）
#[derive(Debug, Serialize, Deserialize)]
pub struct AuthResponse {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grant_brief: Vec<GrantBrief>,
}

/// 授权简报行（PF v2.0.1 握手扩展 grant_brief）：发送方 allow.toml 中面向本次握手对端的
/// 条目摘要——消费端据此计算对端授权的剩余 TTL 与剩余进度（PFA FD-14 显示面数据源）；
/// 简报 = 对端登记事实非授权承诺（授权中立红线），实际可用性仍由登记方 Gate 裁决
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GrantBrief {
    /// 条目 proto 模式（"*" = 任意协议）
    pub proto: String,
    /// 条目 target 资源模式（glob 单段 '*'）
    pub target: String,
    /// 使用有效期秒（自首用起；None = 不过期）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_ttl: Option<u64>,
    /// 该对端首用墙钟 Unix 秒（未首用缺省——倒计时未起算，绑定层空态兜底）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_start: Option<u64>,
    /// 共享有效期秒（与 share_expires_at 配对计算共享剩余进度；None = 不过期）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share_ttl: Option<u64>,
    /// 固化到期 Unix 秒（None = 不过期）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share_expires_at: Option<u64>,
}

// ---------- 4.6.3 服务端口令存储 ----------

/// 口令记录（tokens.toml [[token]]；明文口令不落盘，hash = salt$SHA-256(salt||token) hex）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenRecord {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub hash: String,
    /// 固定口令不过期
    pub fixed: bool,
    /// 0 = 永久；否则 Unix 秒
    pub expires_at: u64,
    pub created_at: u64,
    /// 组角色位（PF v1.4 4.7.1：组口令含角色位，管理员/成员；None = 普通凭据非组口令）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<crate::group::GroupRole>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct TokenFile {
    #[serde(default)]
    token: Vec<TokenRecord>,
}

/// 口令哈希：随机盐 16 字节 + SHA-256(salt || plaintext)，格式 `salt_hex$hash_hex`
fn hash_token(plaintext: &str) -> String {
    let mut salt = [0u8; 16];
    fill_random(&mut salt);
    let mut h = Sha256::new();
    h.update(salt);
    h.update(plaintext.as_bytes());
    format!("{}${:x}", hex_str(&salt), h.finalize())
}

fn verify_hash(plaintext: &str, stored: &str) -> bool {
    let Some((salt_hex, _)) = stored.split_once('$') else {
        return false;
    };
    let Ok(salt) = decode_hex(salt_hex) else {
        return false;
    };
    let mut h = Sha256::new();
    h.update(&salt);
    h.update(plaintext.as_bytes());
    format!("{:x}", h.finalize()) == stored[salt_hex.len() + 1..]
}

/// 服务端口令库（auth 模块独占管理；load 惰性校验过期，sweep 落盘）
pub struct TokenStore {
    path: PathBuf,
    tokens: Vec<TokenRecord>,
}

impl TokenStore {
    pub fn load(path: &Path) -> Result<Self, String> {
        let tokens = match std::fs::read_to_string(path) {
            Ok(s) if !s.trim().is_empty() => toml::from_str::<TokenFile>(&s)
                .map_err(|e| format!("tokens.toml 解析失败: {e}"))?
                .token,
            _ => Vec::new(),
        };
        Ok(Self { path: path.to_path_buf(), tokens })
    }

    /// 签发口令：返回 (记录, 一次性明文)。fixed=true 则永久，否则 created_at + ttl_secs
    pub fn create(
        &mut self,
        name: &str,
        fixed: bool,
        ttl_secs: u64,
        token_id: Option<String>,
    ) -> Result<(TokenRecord, String), String> {
        let now = unix_now();
        let plaintext = random_token();
        let expires_at = if fixed { 0 } else { now + ttl_secs };
        let rec = TokenRecord {
            id: token_id.unwrap_or_else(|| format!("tk-{}", random_hex(4))),
            name: name.to_string(),
            hash: hash_token(&plaintext),
            fixed,
            expires_at,
            created_at: now,
            role: None,
        };
        self.tokens.push(rec.clone());
        self.save()?;
        Ok((rec, plaintext))
    }

    /// 设置/轮换设备固定口令（2026-12-03 GUI「固定口令」：用户自设明文，区别于 create 的随机明文）。
    /// 撤销既有设备固定口令（组口令 fixed=true 但 role=Some，不在撤销范围），新记录 fixed=true、
    /// expires_at=0 永久有效；明文不落盘不回显，仅存哈希。
    pub fn upsert_fixed(&mut self, name: &str, plaintext: &str) -> Result<TokenRecord, String> {
        let plaintext = plaintext.trim();
        if plaintext.is_empty() {
            return Err("固定口令不能为空".into());
        }
        if plaintext.chars().count() > 64 {
            return Err("固定口令过长（≤64 字符）".into());
        }
        // 同义设备固定口令不并存；组口令不受影响
        self.tokens.retain(|t| !(t.fixed && t.role.is_none()));
        let rec = TokenRecord {
            id: "tk-fixed".into(),
            name: name.to_string(),
            hash: hash_token(plaintext),
            fixed: true,
            expires_at: 0,
            created_at: unix_now(),
            role: None,
        };
        self.tokens.push(rec.clone());
        self.save()?;
        Ok(rec)
    }

    /// 签发组口令（PF v1.4 4.7.1：组口令含角色位，首版单个共享组口令；管理员轮换随 rotate）
    pub fn create_group(
        &mut self,
        name: &str,
        role: crate::group::GroupRole,
        fixed: bool,
        ttl_secs: u64,
        token_id: Option<String>,
    ) -> Result<(TokenRecord, String), String> {
        let (mut rec, plaintext) = self.create(name, fixed, ttl_secs, token_id)?;
        rec.role = Some(role);
        if let Some(t) = self.tokens.iter_mut().find(|t| t.id == rec.id) {
            t.role = Some(role);
        }
        self.save()?;
        Ok((rec, plaintext))
    }

    /// 明文口令 → 有效记录（过期视为未登记；AUTH-001）
    pub fn verify(&self, plaintext: &str) -> Option<TokenRecord> {
        let now = unix_now();
        self.tokens
            .iter()
            .find(|t| verify_hash(plaintext, &t.hash) && (t.fixed || t.expires_at > now))
            .cloned()
    }

    pub fn revoke(&mut self, id: &str) -> Result<bool, String> {
        let before = self.tokens.len();
        self.tokens.retain(|t| t.id != id);
        let removed = self.tokens.len() != before;
        if removed {
            self.save()?;
        }
        Ok(removed)
    }

    /// 过期记录 id 清单（不落盘，撤销连带由调用方触发）
    pub fn expired_ids(&self) -> Vec<String> {
        let now = unix_now();
        self.tokens
            .iter()
            .filter(|t| !t.fixed && t.expires_at <= now)
            .map(|t| t.id.clone())
            .collect()
    }

    pub fn list(&self) -> Vec<TokenRecord> {
        self.tokens.clone()
    }

    fn save(&self) -> Result<(), String> {
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let s = toml::to_string_pretty(&TokenFile { token: self.tokens.clone() })
            .map_err(|e| e.to_string())?;
        std::fs::write(&self.path, s).map_err(|e| format!("tokens.toml 写入失败: {e}"))?;
        crate::config::restrict_sensitive_permissions(&self.path);
        Ok(())
    }
}

// ---------- 4.6.5 grants 表（授权来源） ----------

/// 授权来源（fabric peers 展示列）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GrantSource {
    /// 固定口令
    FixedToken,
    /// 临时口令
    TempToken,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GrantRecord {
    pub peer: String,
    pub token_id: String,
    /// 0 = 永久
    pub expires_at: u64,
    pub created_at: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct GrantFile {
    #[serde(default)]
    grant: Vec<GrantRecord>,
}

/// grants.toml（auth 模块管理；allow.toml 由 fabric-convert AllowFileGate 承载）
pub struct GrantStore {
    path: PathBuf,
    grants: Vec<GrantRecord>,
}

impl GrantStore {
    pub fn load(path: &Path) -> Result<Self, String> {
        let grants = match std::fs::read_to_string(path) {
            Ok(s) if !s.trim().is_empty() => toml::from_str::<GrantFile>(&s)
                .map_err(|e| format!("grants.toml 解析失败: {e}"))?
                .grant,
            _ => Vec::new(),
        };
        Ok(Self { path: path.to_path_buf(), grants })
    }

    /// 登记授权（同 peer 同 token 幂等；expires_at=0 表示永久）
    pub fn upsert(&mut self, peer: &str, token_id: &str, expires_at: u64, token_fixed: bool) -> Result<(), String> {
        let now = unix_now();
        let expires = if token_fixed { 0 } else { expires_at };
        if let Some(g) = self
            .grants
            .iter_mut()
            .find(|g| g.peer == peer && g.token_id == token_id)
        {
            g.expires_at = expires;
        } else {
            self.grants.push(GrantRecord {
                peer: peer.to_string(),
                token_id: token_id.to_string(),
                expires_at: expires,
                created_at: now,
            });
        }
        self.save()
    }

    /// 删某口令全部条目（撤销连带）
    pub fn remove_by_token(&mut self, token_id: &str) -> Result<Vec<String>, String> {
        let removed: Vec<String> = self
            .grants
            .iter()
            .filter(|g| g.token_id == token_id)
            .map(|g| g.peer.clone())
            .collect();
        self.grants.retain(|g| g.token_id != token_id);
        if !removed.is_empty() {
            self.save()?;
        }
        Ok(removed)
    }

    /// 当前有效授权（peer → (来源, token_id, expires_at)）
    pub fn active(&self, tokens: &TokenStore) -> HashMap<String, (GrantSource, String, u64)> {
        let now = unix_now();
        let list = tokens.list();
        let fixed: HashMap<&str, bool> = list.iter().map(|t| (t.id.as_str(), t.fixed)).collect();
        self.grants
            .iter()
            .filter(|g| g.expires_at == 0 || g.expires_at > now)
            .filter_map(|g| {
                // token 已被删除（CLI revoke，sweep 未及的过渡态）不显示为授权
                let is_fixed = *fixed.get(g.token_id.as_str())?;
                Some((
                    g.peer.clone(),
                    (
                        if is_fixed { GrantSource::FixedToken } else { GrantSource::TempToken },
                        g.token_id.clone(),
                        g.expires_at,
                    ),
                ))
            })
            .collect()
    }

    fn save(&self) -> Result<(), String> {
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let s = toml::to_string_pretty(&GrantFile { grant: self.grants.clone() })
            .map_err(|e| e.to_string())?;
        std::fs::write(&self.path, s).map_err(|e| format!("grants.toml 写入失败: {e}"))?;
        crate::config::restrict_sensitive_permissions(&self.path);
        Ok(())
    }
}

// ---------- 4.6.5 失败限速（独立计数，不复用违规治理） ----------

/// per-peer 失败限速：窗口 60s 内 ≥5 次失败 → 封禁 10 分钟（AUTH-003）
#[derive(Default)]
pub struct RateLimiter {
    inner: Mutex<RateInner>,
}

#[derive(Default)]
struct RateInner {
    failures: HashMap<String, Vec<Instant>>,
    banned_until: HashMap<String, Instant>,
}

impl RateLimiter {
    /// 对端是否处于封禁窗口
    pub fn is_banned(&self, peer: &str) -> bool {
        let mut g = self.inner.lock().expect("poisoned");
        let now = Instant::now();
        match g.banned_until.get(peer) {
            Some(t) if *t > now => true,
            Some(_) => {
                g.banned_until.remove(peer);
                false
            }
            None => false,
        }
    }

    /// 记录一次失败；达到 5 次/分钟则进入封禁
    pub fn record_failure(&self, peer: &str) {
        let mut g = self.inner.lock().expect("poisoned");
        let now = Instant::now();
        let should_ban = {
            let list = g.failures.entry(peer.to_string()).or_default();
            list.retain(|t| now.duration_since(*t) < RATE_LIMIT_WINDOW);
            list.push(now);
            list.len() >= RATE_LIMIT_MAX
        };
        if should_ban {
            g.banned_until.insert(peer.to_string(), now + BAN_WINDOW);
            g.failures.remove(peer);
        }
    }

    /// 验证成功清零计数
    pub fn clear(&self, peer: &str) {
        let mut g = self.inner.lock().expect("poisoned");
        g.failures.remove(peer);
        g.banned_until.remove(peer);
    }
}

// ---------- 4.6.2 verified 连接级状态（watch/Notify 供出站侧等待） ----------

/// verified：per-peer 连接级内存状态；断连即复位（clear），重连需重新验证。
/// verified 集合与等待通道分离：entry 存在只代表"有人在等"，不代表已验证。
#[derive(Default)]
pub struct VerifiedSet {
    verified: Mutex<std::collections::HashSet<String>>,
    waiters: Mutex<HashMap<String, Arc<Notify>>>,
}

impl VerifiedSet {
    /// 标记已验证并唤醒等待方
    pub fn mark(&self, peer: &str) {
        self.verified
            .lock()
            .expect("poisoned")
            .insert(peer.to_string());
        if let Some(n) = self.waiters.lock().expect("poisoned").get(peer) {
            n.notify_waiters();
        }
    }

    pub fn is_verified(&self, peer: &str) -> bool {
        self.verified.lock().expect("poisoned").contains(peer)
    }

    /// 复位（断连/撤销连带）
    pub fn clear(&self, peer: &str) {
        self.verified.lock().expect("poisoned").remove(peer);
        self.waiters.lock().expect("poisoned").remove(peer);
    }

    /// 等待对端 verified（出站客户端验证完成后被 mark 唤醒）
    pub async fn wait(&self, peer: &str, timeout: Duration) -> Result<(), String> {
        let notify = {
            let mut g = self.waiters.lock().expect("poisoned");
            g.entry(peer.to_string()).or_default().clone()
        };
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if self.is_verified(peer) {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(format!("等待 {peer} 口令验证超时"));
            }
            tokio::select! {
                _ = notify.notified() => {}
                _ = tokio::time::sleep(Duration::from_millis(50)) => {}
            }
        }
    }
}

// ---------- 4.6.4 出站目标表 ----------

/// 出站凭据条目（[[peer]] 持久表或 tunnel open 临时直传）
#[derive(Debug, Clone)]
pub struct TargetEntry {
    pub addr: String,
    pub token: String,
    pub name: String,
}

/// 目标表（key = 目标短 id 16 hex；防冒充校验：连接实际 PeerId 短 id 必须命中条目）
#[derive(Default)]
pub struct TargetStore {
    targets: Mutex<HashMap<String, TargetEntry>>,
}

impl TargetStore {
    pub fn upsert(&self, short_id: &str, entry: TargetEntry) {
        self.targets
            .lock()
            .expect("poisoned")
            .insert(short_id.to_string(), entry);
    }

    pub fn get(&self, short_id: &str) -> Option<TargetEntry> {
        self.targets.lock().expect("poisoned").get(short_id).cloned()
    }

    /// fabric.toml [[peer]] 载入（非法短 id 条目跳过）
    pub fn load_config(&self, peers: &[crate::config::PeerSection]) {
        for p in peers {
            if p.id.len() != 16 || !p.id.chars().all(|c| c.is_ascii_hexdigit()) {
                tracing::warn!(id = %p.id, "[[peer]] 短 id 非 16 hex，跳过");
                continue;
            }
            // 表键口径：16 hex 小写（运行时 short_id_from_lp 产出小写 hex），
            // 配置侧大写输入在此归一化，否则凭据永不命中
            self.upsert(
                &p.id.to_lowercase(),
                TargetEntry { addr: p.addr.clone(), token: p.token.clone(), name: p.name.clone() },
            );
        }
    }
}

// ---------- 4.6.5 auth 聚合状态（FabricNode 持有） ----------

/// auth 组件聚合：口令库 / grants / 限速 / verified / 目标表 / allow.toml 运行视图
pub struct AuthState {
    /// 本端短 id
    pub own_short_id: String,
    /// 服务端口令库（服务端角色验证 + token 管理）
    pub tokens: Mutex<TokenStore>,
    /// 授权来源表
    pub grants: Mutex<GrantStore>,
    pub rate: RateLimiter,
    pub verified: VerifiedSet,
    /// 本端作为 client 成功验证过对端的记录（verified 不区分方向：其值可能仅来自
    /// 本端做过 server——那只说明对端登记过本端，不代表本端向对端完成过 client
    /// 验证；幂等拨号补发验证以此为判据，避免漏发也避免重复）
    pub client_verified: VerifiedSet,
    /// 出站凭据目标表
    pub targets: TargetStore,
    /// allow.toml 运行视图（验证通过自动登记后立即对 Gate 生效）
    pub(crate) allow_view: std::sync::RwLock<AllowFileGate>,
    /// 对端协议能力表（AUTH 握手双向交换结果：peer → 对端 Registry 注册的协议名集；
    /// 节点级保留不清除——离线对端不进 peers 快照，能力信息随重连握手幂等覆盖）
    pub peer_caps: Mutex<HashMap<String, Vec<String>>>,
    /// 对端授权简报表（AUTH 握手 grant_brief 双向交换结果，PF v2.0.1：peer → 对端面向本端的
    /// allow 条目摘要；同 peer_caps 口径——节点级保留、随重连握手幂等覆盖、不持久化）
    pub peer_grants: Mutex<HashMap<String, Vec<GrantBrief>>>,
    allow_path: Option<PathBuf>,
    /// 口令库磁盘路径（运行态重读通道：CLI token create/revoke 对 serve 实例生效）
    tokens_path: PathBuf,
}

impl AuthState {
    /// 装配（node.rs new()：keypair 之后调用）；allow_file 未配置时缺省 ~/.fabric/allow.toml
    pub fn new(config: &crate::config::NodeConfig, own: &libp2p::PeerId) -> Result<Arc<Self>, String> {
        let tokens_path = config.tokens_file();
        let grants_path = tokens_path.with_file_name("grants.toml");
        let tokens = TokenStore::load(&tokens_path)?;
        let grants = GrantStore::load(&grants_path)?;
        let allow_path = Some(
            config
                .allow_file
                .clone()
                .unwrap_or_else(|| crate::config::NodeConfig::default_fabric_dir().join("allow.toml")),
        );
        let allow_view = AllowFileGate::load(allow_path.as_ref().expect("allow_path 已设置"))
            .map_err(|e| e.to_string())?;
        // share 基准固化（PF v1.4 7.4.1）：手编条目只写了 share_ttl 时，按本次装配时刻起算
        // 到期时刻并落盘——此后运行态 reload 读到固化值，不随重读漂移
        let mut view = allow_view;
        let mut fixed = false;
        let now = unix_now();
        for e in view.entries_mut() {
            if e.share_ttl.is_some() && e.share_expires_at.is_none() {
                e.share_expires_at = Some(now + e.share_ttl.unwrap_or(0));
                fixed = true;
            }
        }
        if fixed {
            if let Err(e) = view.save(allow_path.as_ref().expect("allow_path 已设置")) {
                tracing::warn!(err = %e, "allow.toml share 基准固化落盘失败");
            }
        }
        Ok(Arc::new(Self {
            own_short_id: short_id_from_lp(own),
            tokens: Mutex::new(tokens),
            grants: Mutex::new(grants),
            rate: RateLimiter::default(),
            verified: VerifiedSet::default(),
            client_verified: VerifiedSet::default(),
            targets: TargetStore::default(),
            allow_view: std::sync::RwLock::new(view),
            peer_caps: Mutex::new(HashMap::new()),
            peer_grants: Mutex::new(HashMap::new()),
            allow_path,
            tokens_path,
        }))
    }

    /// 登记对端协议能力（AUTH 握手交换结果；重复握手幂等覆盖）
    pub fn note_peer_caps(&self, peer: &str, caps: Vec<String>) {
        if caps.is_empty() {
            return; // 旧版本对端无能力上报——保留既有登记（重连降级不丢能力）
        }
        self.peer_caps.lock().expect("poisoned").insert(peer.to_string(), caps);
    }

    /// 查询对端协议能力（未握手或旧版本对端返回空集）
    pub fn peer_caps_of(&self, peer: &str) -> Vec<String> {
        self.peer_caps
            .lock()
            .expect("poisoned")
            .get(peer)
            .cloned()
            .unwrap_or_default()
    }

    /// 登记对端授权简报（AUTH 握手 grant_brief 交换结果，PF v2.0.1；重复握手幂等覆盖）。
    /// 空集不覆盖——与 peer_caps 同口径：旧对端无字段信封兼容为空集，不丢既有登记。
    pub fn note_peer_grants(&self, peer: &str, brief: Vec<GrantBrief>) {
        if brief.is_empty() {
            return;
        }
        self.peer_grants
            .lock()
            .expect("poisoned")
            .insert(peer.to_string(), brief);
    }

    /// 查询对端授权简报（未握手或旧版本对端返回空集）
    pub fn peer_grants_of(&self, peer: &str) -> Vec<GrantBrief> {
        self.peer_grants
            .lock()
            .expect("poisoned")
            .get(peer)
            .cloned()
            .unwrap_or_default()
    }

    /// 面向指定对端的授权简报（PF v2.0.1 握手 grant_brief 载荷填充源）：本端 allow.toml 中
    /// peer 精确匹配或 "*" 通配命中的条目 + 该对端首用墙钟（未首用缺省）；他端条目不入简报。
    pub fn grant_brief_for(&self, peer: &str) -> Vec<GrantBrief> {
        let view = self.allow_view.read().expect("poisoned");
        view.entries()
            .iter()
            .filter(|e| e.peer == "*" || e.peer == peer)
            .map(|e| GrantBrief {
                proto: e.proto.clone(),
                target: e.target.clone(),
                usage_ttl: e.usage_ttl,
                usage_start: view.first_used_of(peer, e),
                share_ttl: e.share_ttl,
                share_expires_at: e.share_expires_at,
            })
            .collect()
    }

    /// allow 首用表全量读面（PF v2.0.1 TTL 显示面查询数据源；allow_usage_expired 同模式）
    pub fn allow_usage_starts(&self) -> Vec<(String, String, String, String, u64)> {
        self.allow_view
            .read()
            .expect("poisoned")
            .usage_starts()
    }

    /// 运行态重读口令库（PF 4.6.3：CLI token create/revoke 是独立进程，serve 实例经此通道感知）。
    /// 重读失败保留内存旧表（磁盘暂时不可读不阻断验证）。
    pub fn reload_tokens(&self) {
        // 全程持锁：文件读取与内存覆盖必须与运行态写互斥（PF 4.6.3 CLI 感知通道）。
        // 否则与 token 签发的中间落盘窗口竞争：签发持锁期间先 save 中间态（role 未置位），
        // 本方法的锁外读恰好读到中间态文件、等锁后覆盖内存，抹掉签发的最终写——
        // 内存与文件不一致（实测 ac4 3/3 翻车 + 插桩直接观测到 reload 覆盖中间态）。
        // 锁内读文件开销可忽略（文件极小）。
        let mut guard = self.tokens.lock().expect("poisoned");
        match TokenStore::load(&self.tokens_path) {
            Ok(fresh) => *guard = fresh,
            Err(e) => tracing::warn!(err = %e, "tokens.toml 运行态重读失败，沿用内存旧表"),
        }
    }

    /// 运行态重读 allow.toml（CLI allow/grant 直写文件后 serve 实例感知；与 reload_tokens 同模式）。
    /// replace_entries 换条目集但保留仍命中条目的 usage 首用墙钟（reload 不丢计时，
    /// 否则到期中的条目被意外续期）；无 allow 文件时跳过。
    pub fn reload_allow(&self) {
        let Some(p) = &self.allow_path else { return };
        // 全程持锁：文件读取与内存覆盖必须与运行态写互斥（与 reload_tokens 同构）。
        // 原锁外读版本与写方竞争：写方持锁改内存后锁外落盘的窗口内，本方法读到旧文件、
        // 等锁后覆盖内存，抹掉刚生效的写（文件新、内存旧）。锁内读文件开销可忽略（文件极小）。
        let mut guard = self.allow_view.write().expect("poisoned");
        match AllowFileGate::load(p) {
            Ok(fresh) => guard.replace_entries(fresh.into_entries()),
            Err(e) => tracing::warn!(err = %e, "allow.toml 运行态重读失败，沿用内存旧表"),
        }
    }

    /// allow 落盘（关联函数，调用方必须持 allow_view 写锁时调用）：文件 IO 与内存写同锁互斥，
    /// 与 tokens 的「锁内 save」同构。2026-12-08 撤销原「锁外执行不阻塞 admit」设计——
    /// 两段式（锁内改内存→锁外落盘）给 reload 的文件读留出竞争窗口（见 reload_allow 注释）。
    /// persist 仅发生在登记/撤销/回收时（非 admit 热路径）且文件极小，持锁开销可忽略。
    /// 失败告警不阻断（运行态已生效）。
    fn persist_allow(path: Option<&PathBuf>, snapshot: &[AllowEntry], ctx: &str) {
        let Some(p) = path else { return };
        let raw = match AllowFileGate::to_toml(snapshot) {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(ctx, err = %e, "allow.toml 序列化失败，沿用内存新表");
                return;
            }
        };
        if let Err(e) = std::fs::write(p, raw) {
            tracing::warn!(ctx, err = %e, "allow.toml 落盘失败，沿用内存新表");
        }
    }

    /// 验证通过自动登记（peer=X proto=* target=*；已有该 peer 条目不重复）
    pub fn register_allow(&self, peer: &str) {
        // 全程持锁：内存写 + 文件落盘互斥（与 tokens save 同构，见 persist_allow 注释）
        let mut view = self.allow_view.write().expect("poisoned");
        if view.entries().iter().any(|e| e.peer == peer) {
            return;
        }
        view.add(AllowEntry::new(peer, "*"));
        Self::persist_allow(self.allow_path.as_ref(), view.entries(), "自动登记");
    }

    /// 撤销对端 allow 条目（过期连带撤销）；replace_entries 同步清理该端首用记录（保留其余墙钟）
    pub fn revoke_allow(&self, peer: &str) {
        // 全程持锁（同 register_allow）
        let mut view = self.allow_view.write().expect("poisoned");
        let kept: Vec<AllowEntry> =
            view.entries().iter().filter(|e| e.peer != peer).cloned().collect();
        view.replace_entries(kept);
        Self::persist_allow(self.allow_path.as_ref(), view.entries(), "撤销");
    }

    /// 设备页绑定面登记（批次④）：peer×proto×target + 双 TTL（秒；0 = 不过期不设置）。
    /// 与 register_allow（AUTH 验证自动登记）同持久化路径；重复条目语义上视为同一权限，不去重。
    pub fn allow_add(
        &self,
        peer: &str,
        proto: &str,
        target: &str,
        usage_ttl_secs: u64,
        share_ttl_secs: u64,
    ) -> Result<(), FabricError> {
        // 全程持锁：内存写 + 文件落盘互斥（与 tokens save 同构）；落盘失败传播错误
        // 但内存不回滚（运行态已生效，调用方按错误提示）
        let mut view = self.allow_view.write().expect("poisoned");
        view.add(
            AllowEntry::new(peer, proto)
                .with_target(target)
                .with_usage_ttl(usage_ttl_secs)
                .with_share_ttl(share_ttl_secs),
        );
        match &self.allow_path {
            Some(p) => {
                let raw = AllowFileGate::to_toml(view.entries())?;
                std::fs::write(p, raw)?;
                Ok(())
            }
            None => Ok(()),
        }
    }

    /// 精确匹配回收（批次④ 设备页：二级行 = 端×proto×target；一级行 peer="*" 同组跨端下线）。
    /// 返回移除条目数（0 = 无匹配，绑定层转错误提示）；replace_entries 同步清理被移除
    /// 条目的 usage 首用记录；落盘失败沿用 revoke_allow 口径（运行态已下线，告警不阻断）。
    pub fn allow_revoke(&self, peer: &str, proto: &str, target: &str) -> usize {
        // 全程持锁（同 register_allow）
        let mut view = self.allow_view.write().expect("poisoned");
        let kept: Vec<AllowEntry> = view
            .entries()
            .iter()
            .filter(|e| {
                !((peer == "*" || e.peer == peer) && e.proto == proto && e.target == target)
            })
            .cloned()
            .collect();
        let removed = view.entries().len() - kept.len();
        if removed == 0 {
            return 0;
        }
        view.replace_entries(kept);
        Self::persist_allow(self.allow_path.as_ref(), view.entries(), "回收");
        removed
    }

    /// 连带撤销（PF 4.6.3）：过期临时口令 + 已被 CLI revoke 删除的口令（stale grants）
    /// → 删 grants + 删 allow + verified 复位；返回受影响 peer 清单（调用方负责断连）。
    /// 开头重读 tokens.toml，保证 serve 运行态能感知 CLI 侧撤销。
    pub fn sweep_expired(&self) -> Vec<String> {
        self.reload_tokens();
        self.reload_allow();
        let (expired, known) = {
            let t = self.tokens.lock().expect("poisoned");
            let known: std::collections::HashSet<String> =
                t.list().iter().map(|x| x.id.clone()).collect();
            (t.expired_ids(), known)
        };
        // stale：grants 仍引用但 token 记录已被删除（撤销中，连带链未跑完的过渡态）
        let stale: Vec<String> = self
            .grants
            .lock()
            .expect("poisoned")
            .grants
            .iter()
            .map(|g| g.token_id.clone())
            .filter(|id| !known.contains(id))
            .collect();
        let mut peers = Vec::new();
        for id in expired.into_iter().chain(stale) {
            let removed = self
                .grants
                .lock()
                .expect("poisoned")
                .remove_by_token(&id)
                .unwrap_or_default();
            for peer in removed {
                self.revoke_allow(&peer);
                self.verified.clear(&peer);
                self.client_verified.clear(&peer);
                peers.push(peer);
            }
        }
        peers
    }

    /// share 到期回收（PF v1.4 7.4.1 serve 侧定时器）：到期条目下线并落盘；返回回收条目
    /// （调用方按条目断在建会话；历史统计保留）。
    pub fn sweep_allow_ttl(&self, now: u64) -> Vec<AllowEntry> {
        // 全程持锁：内存写 + 文件落盘互斥（与 tokens save 同构，见 persist_allow 注释）
        let mut view = self.allow_view.write().expect("poisoned");
        let expired = view.sweep_share_expired(now);
        if !expired.is_empty() {
            Self::persist_allow(self.allow_path.as_ref(), view.entries(), "share 到期回收");
        }
        expired
    }

    /// usage 到期清单（serve 定时器断会话数据源）：(消费端 PeerId, 条目 proto, 条目 target 模式)
    pub fn allow_usage_expired(&self, now: u64) -> Vec<(String, String, String)> {
        self.allow_view
            .read()
            .expect("poisoned")
            .usage_expired(now)
    }

    /// usage 续期（PF v1.4 7.4.1）：重置该消费端匹配条目的墙钟起点（allow renew IPC 数据面）；
    /// 返回重置条目数（0 = 无匹配）
    pub fn allow_renew(&self, peer: &str, proto: &str, target: &str) -> usize {
        self.allow_view
            .read()
            .expect("poisoned")
            .renew_usage(peer, proto, target)
    }
}

/// allow.toml Gate 包装：auth 自动登记后运行视图立即生效（Gate 语义仍归 fabric-convert，红线不动）
pub struct AuthAllowGate {
    pub(crate) auth: Arc<AuthState>,
}

impl Gate for AuthAllowGate {
    fn admit(&self, req: &StreamRequest) -> GateDecision {
        self.auth.allow_view.read().expect("poisoned").admit(req)
    }
}

// ---------- 4.6.2 auth 客户端（出站验证）与服务器（入站验证） ----------

/// auth 子流等待窗口
const AUTH_WAIT: Duration = Duration::from_secs(10);

/// 本端 Registry 注册协议名集（AUTH 握手 capabilities 上报载荷）
fn local_protos(node: &crate::node::FabricNode) -> Vec<String> {
    node.convert.registry.protos().into_iter().map(String::from).collect()
}

/// 出站验证客户端（Dialer 方向 ConnectionEstablished 触发）：
/// 有凭据 → 开 auth 子流发请求（携带本端能力集）→ ok 则 mark verified + 登记对端能力；
/// 无凭据跳过（可用性交对端强制首协议裁决）
pub(crate) async fn run_auth_client(
    node: &crate::node::FabricNode,
    lp_peer: libp2p::PeerId,
) -> Result<(), String> {
    let peer = lp_peer.to_string();
    let target_short = short_id_from_lp(&lp_peer);
    // 出站凭据（目标短 id 命中才发起——短 id 不匹配视为配置错连，不验证）
    let Some(entry) = node.auth.targets.get(&target_short) else {
        tracing::debug!(peer = %peer, "无出站凭据，跳过 auth");
        return Ok(());
    };
    let protocol = libp2p::StreamProtocol::try_from_owned(AUTH_PROTO.to_string())
        .map_err(|e| format!("auth 协议名非法: {e}"))?;
    let stream = crate::runtime::open_stream_with_retry(&node.control, lp_peer, protocol, AUTH_WAIT)
        .await
        .map_err(|e| format!("auth 子流打开失败: {e}"))?;
    let mut io = SessionIo::new(Box::new(stream.compat()));
    let req = AuthRequest {
        id: node.auth.own_short_id.clone(),
        token: entry.token,
        capabilities: local_protos(node),
        // 授权简报（PF v2.0.1）：本端面向应答端的 allow 条目摘要
        grant_brief: node.auth.grant_brief_for(&peer),
    };
    let payload =
        serde_json::to_vec(&req).map_err(|e| format!("auth 请求编码失败: {e}"))?;
    io.writer
        .send(Frame::new(FrameKind::Meta, 0, payload).map_err(|e| e.to_string())?)
        .await
        .map_err(|e| format!("auth 请求发送失败: {e}"))?;
    let frame = tokio::time::timeout(AUTH_WAIT, io.reader.next())
        .await
        .map_err(|_| format!("等待 {peer} auth 响应超时"))?;
    match frame {
        None => Err("对端关闭 auth 子流".into()),
        Some(Err(e)) => Err(format!("auth 子流读取失败: {e}")),
        Some(Ok(f)) if f.kind == FrameKind::Meta => {
            let resp: AuthResponse = serde_json::from_slice(&f.payload)
                .map_err(|e| format!("auth 响应解析失败: {e}"))?;
            if resp.ok {
                node.auth.verified.mark(&peer);
                node.auth.client_verified.mark(&peer);
                // 验证成功补喂 kad 路由表（2026-12-09 网格污染治理：identify 先于 AUTH 完成，
                // 设备对端此刻才取得喂表资格；事件循环内白名单判断后喂入）
                let _ = node.cmd_tx.try_send(crate::runtime::Command::KadFeed { peer: peer.clone() });
                // 对端能力登记（AuthResponse.capabilities；旧对端空集时保留既有登记）
                node.auth.note_peer_caps(&peer, resp.capabilities);
                // 对端授权简报登记（AuthResponse.grant_brief，PF v2.0.1；旧对端空集时保留既有登记）
                node.auth.note_peer_grants(&peer, resp.grant_brief);
                // AUTH 完成事件（PF v1.7：能力交换落账时点上抛，上层据此重拉 peers/授权树）
                let _ = node.event_tx.try_send(crate::events::NodeEvent::PeerVerified(
                    fabric_convert::peer::PeerId::new(peer.clone()),
                ));
                tracing::info!(peer = %peer, "出站口令验证通过（已授权）");
                Ok(())
            } else {
                Err(resp.error.unwrap_or_else(|| AUTH_ERR_BAD_TOKEN.into()))
            }
        }
        Some(Ok(_)) => Err("auth 响应帧非法".into()),
    }
}

/// 入站验证服务器（spawn_accept AUTH_PROTO 分支）：
/// 限速检查 → 解析信封 → 验口令 → grants/allow 登记 → mark verified；失败回错误码 + 断连
pub(crate) async fn handle_auth_inbound(
    node: Arc<crate::node::FabricNode>,
    lp_peer: libp2p::PeerId,
    stream: libp2p::Stream,
) {
    let peer = lp_peer.to_string();
    let mut io = SessionIo::new(Box::new(stream.compat()));
    match auth_server_flow(&node, &mut io, &peer).await {
        Ok(()) => tracing::info!(peer = %peer, "入站口令验证通过（已自动登记授权）"),
        Err((code, msg, record)) => {
            // 失败响应（ok=false + error 码）后断连整条连接（PF 4.6.5）
            if let Ok(payload) = serde_json::to_vec(&AuthResponse { ok: false, error: Some(code.clone()), capabilities: Vec::new(), grant_brief: Vec::new() }) {
                if let Ok(f) = Frame::new(FrameKind::Meta, 0, payload) {
                    let _ = io.writer.send(f).await;
                }
            }
            if record {
                node.auth.rate.record_failure(&peer);
            }
            tracing::warn!(peer = %peer, %code, %msg, "口令验证失败，断连");
            let _ = node.cmd_tx.send(crate::runtime::Command::Disconnect { peer }).await;
        }
    }
}

/// 服务端验证流程：返回 Ok = 验证通过；Err = (错误码, 说明, 是否计失败)
async fn auth_server_flow(
    node: &crate::node::FabricNode,
    io: &mut SessionIo,
    peer: &str,
) -> Result<(), (String, String, bool)> {
    // 封禁窗口（AUTH-003；独立计数不入违规治理通道）
    if node.auth.rate.is_banned(peer) {
        return Err((AUTH_ERR_RATE_LIMITED.into(), "验证失败过频，封禁中".into(), false));
    }
    // 读请求帧（超时防护 + 未认证预算 charge，FR-SESS-05）
    let frame = tokio::time::timeout(AUTH_WAIT, io.reader.next()).await.map_err(|_| {
        (AUTH_ERR_BAD_ENVELOPE.into(), "auth 请求超时".into(), true)
    })?;
    let frame = match frame {
        Some(Ok(f)) => f,
        _ => return Err((AUTH_ERR_BAD_ENVELOPE.into(), "auth 请求流异常".into(), true)),
    };
    // 预算 charge（防慢速攻击占资源；per-peer 台账累计，与业务子流共享额度，FR-SESS-05）
    let charged = frame.payload.len() + fabric_convert::frame::HEADER_LEN;
    if node.convert.budget_ledger.charge(&node.convert.budget, peer, charged) == BudgetVerdict::Exceeded {
        return Err((AUTH_ERR_BAD_ENVELOPE.into(), "未认证流量预算超限".into(), true));
    }
    if frame.kind != FrameKind::Meta {
        return Err((AUTH_ERR_BAD_ENVELOPE.into(), "auth 首帧须为 META".into(), true));
    }
    let req: AuthRequest = serde_json::from_slice(&frame.payload)
        .map_err(|e| (AUTH_ERR_BAD_ENVELOPE.into(), format!("信封非法: {e}"), true))?;
    // 请求 id 与实际连接 PeerId 短 id 比对（防转发冒充）
    let actual_short = short_id_of(peer).unwrap_or_default();
    if req.id != actual_short {
        return Err((
            AUTH_ERR_BAD_ENVELOPE.into(),
            format!("请求短 id {} 与连接对端短 id {actual_short} 不符", req.id),
            true,
        ));
    }
    // 口令验证（过期视为未登记；AUTH-001）；验证前重读口令库——CLI token create/revoke
    // 是独立进程，serve 实例经此通道感知新增与撤销（PF 4.6.3 运行态生效口径）
    node.auth.reload_tokens();
    let Some(token_rec) = node.auth.tokens.lock().expect("poisoned").verify(&req.token) else {
        return Err((AUTH_ERR_BAD_TOKEN.into(), "口令错误或未登记".into(), true));
    };
    // 验证通过：grants 登记 → allow 自动登记 → verified mark → 限速清零
    node.auth
        .grants
        .lock()
        .expect("poisoned")
        .upsert(peer, &token_rec.id, token_rec.expires_at, token_rec.fixed)
        .unwrap_or_else(|e| tracing::warn!(peer, err = %e, "grants 登记失败"));
    node.auth.register_allow(peer);
    node.auth.verified.mark(peer);
    node.auth.rate.clear(peer);
    // 验证成功补喂 kad 路由表（2026-12-09 网格污染治理；出站侧同此，见 run_auth_client）
    let _ = node.cmd_tx.try_send(crate::runtime::Command::KadFeed { peer: peer.to_string() });
    // 对端能力登记（AuthRequest.capabilities；旧对端空集时保留既有登记）
    node.auth.note_peer_caps(peer, req.capabilities);
    // 对端授权简报登记（AuthRequest.grant_brief，PF v2.0.1；旧对端空集时保留既有登记）
    node.auth.note_peer_grants(peer, req.grant_brief);
    // AUTH 完成事件（PF v1.7：能力交换落账时点上抛，上层据此重拉 peers/授权树）
    let _ = node.event_tx.try_send(crate::events::NodeEvent::PeerVerified(
        fabric_convert::peer::PeerId::new(peer.to_string()),
    ));
    // 组角色入组（PF v1.4 4.7.2：组口令（含角色位）验证通过进入成员表；普通凭据无角色位不入组；
    // 重复入组（重连）幂等无变更。变更时推送 notify，其余成员靠 revision 补拉同步）
    if let Some(role) = token_rec.role {
        if node.group.on_verified(peer, role) {
            crate::group::group_push_notify(node);
        }
    }
    let payload = serde_json::to_vec(&AuthResponse {
        ok: true,
        error: None,
        capabilities: local_protos(node),
        // 授权简报（PF v2.0.1）：本端面向请求端的 allow 条目摘要
        grant_brief: node.auth.grant_brief_for(peer),
    })
    .map_err(|e| (AUTH_ERR_BAD_ENVELOPE.into(), format!("响应编码失败: {e}"), false))?;
    io.writer
        .send(Frame::new(FrameKind::Meta, 0, payload).map_err(|e| (AUTH_ERR_BAD_ENVELOPE.into(), e.to_string(), false))?)
        .await
        .map_err(|e| (AUTH_ERR_BAD_ENVELOPE.into(), format!("响应发送失败: {e}"), false))?;
    Ok(())
}

// ---------- 内部工具 ----------

pub(crate) fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn hex_str(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn decode_hex(s: &str) -> Result<Vec<u8>, ()> {
    if s.len() % 2 != 0 {
        return Err(());
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|_| ()))
        .collect()
}

fn random_hex(n_bytes: usize) -> String {
    let mut buf = vec![0u8; n_bytes];
    fill_random(&mut buf);
    hex_str(&buf)
}

/// 一次性明文口令：8 hex 字符（4 随机字节；2026-12-01 用户决策由 32 位收窄，
/// 32bit 熵 + 1h TTL + AUTH-003 限速封禁兜底）
fn random_token() -> String {
    random_hex(4)
}

/// 随机填充（rand crate 前端；失败回退 /dev/urandom）
fn fill_random(buf: &mut [u8]) {
    use rand::RngCore;
    rand::rngs::OsRng.fill_bytes(buf);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 封禁过期自动解封 + clear 重置（2026-11-30 单测缺口补齐）
    #[test]
    fn rate_limiter_ban_expiry_and_clear_reset() {
        let rl = RateLimiter::default();
        for _ in 0..RATE_LIMIT_MAX {
            rl.record_failure("p1");
        }
        assert!(rl.is_banned("p1"), "窗口内 5 次失败应封禁");

        // 手动把封禁截止拨到过去，模拟 BAN_WINDOW（600s）时间流逝
        rl.inner
            .lock()
            .expect("poisoned")
            .banned_until
            .insert("p1".into(), std::time::Instant::now() - std::time::Duration::from_secs(1));
        assert!(!rl.is_banned("p1"), "封禁过期应自动解封并移除条目");
        assert!(!rl.is_banned("p1"), "解封后条目已移除，重复查询不封禁");

        // clear 清零：重新累计，单次失败不封禁
        for _ in 0..(RATE_LIMIT_MAX - 1) {
            rl.record_failure("p2");
        }
        rl.clear("p2");
        rl.record_failure("p2");
        assert!(!rl.is_banned("p2"), "clear 后计数重置，1 次失败不封禁");
    }

    fn tmp_path(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "fabric-auth-test-{}-{tag}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        dir.join(tag)
    }

    #[test]
    fn short_id_is_deterministic_16hex() {
        let a = short_id_of("12D3KooWRm8J3CgBfYdwpHKyRsFUtZbDgLzDfmJgNZ1TYfcsALmq").unwrap();
        let b = short_id_of("12D3KooWRm8J3CgBfYdwpHKyRsFUtZbDgLzDfmJgNZ1TYfcsALmq").unwrap();
        assert_eq!(a, b);
        assert_eq!(a.len(), 16);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(short_id_of("not-a-peer-id").is_none());
    }

    #[test]
    fn token_create_verify_revoke_roundtrip() {
        let path = tmp_path("tokens.toml");
        let mut store = TokenStore::load(&path).unwrap();
        let (rec, plaintext) = store.create("测试", false, 3600, None).unwrap();
        assert!(!rec.fixed && rec.expires_at > rec.created_at);
        assert!(store.verify(&plaintext).is_some());
        assert!(store.verify("wrong-token").is_none());
        // 重载后哈希仍可验证（落盘持久性）
        let store2 = TokenStore::load(&path).unwrap();
        assert_eq!(store2.list().len(), 1);
        assert!(store2.verify(&plaintext).is_some());
        // 撤销后失效（重载亦然）
        assert!(store.revoke(&rec.id).unwrap());
        assert!(store.verify(&plaintext).is_none());
        let store3 = TokenStore::load(&path).unwrap();
        assert!(store3.list().is_empty());
    }

    /// 临时口令明文 8 位 hex（2026-12-01 用户决策：32 位太长难手输；
    /// 熵 32bit + 1h TTL + AUTH-003 限速封禁兜底，爆破不可行）
    #[test]
    fn random_token_is_8hex() {
        let t = random_token();
        assert_eq!(t.len(), 8, "口令明文应为 8 字符");
        assert!(t.chars().all(|c| c.is_ascii_hexdigit()), "口令明文应为 hex");
        let mut store = TokenStore::load(&tmp_path("tokens-len.toml")).unwrap();
        let (_, plaintext) = store.create("长度", false, 3600, None).unwrap();
        assert_eq!(plaintext.len(), 8, "签发明文应为 8 字符");
    }

    #[test]
    fn token_expired_is_rejected() {
        let path = tmp_path("tokens-exp.toml");
        let mut store = TokenStore::load(&path).unwrap();
        // ttl=0：立即过期
        let (rec, plaintext) = store.create("短TTL", false, 0, None).unwrap();
        assert!(store.verify(&plaintext).is_none());
        assert!(store.expired_ids().contains(&rec.id));
    }

    #[test]
    fn grant_upsert_and_remove_by_token() {
        let dir = tmp_path("grants");
        let tpath = dir.join("tokens.toml");
        let path = dir.join("grants.toml");
        // active() 要求 token 真实存在（缺失即撤销过渡态，不显示授权——P1-3 语义）
        let mut tokens = TokenStore::load(&tpath).unwrap();
        let (tk1, _) = tokens.create("固定", true, 0, Some("tk-1".into())).unwrap();
        let (tk2, _) = tokens.create("临时", false, 3600, Some("tk-2".into())).unwrap();
        assert_eq!(tk1.id, "tk-1");
        assert_eq!(tk2.id, "tk-2");
        let mut grants = GrantStore::load(&path).unwrap();
        grants.upsert("peerA", "tk-1", 0, true).unwrap();
        grants.upsert("peerA", "tk-1", 0, true).unwrap(); // 幂等
        grants.upsert("peerB", "tk-2", unix_now() + 100, false).unwrap();
        assert_eq!(grants.active(&tokens).len(), 2);
        // 模拟 CLI revoke：删除 tk-1 记录 → active 立即不再显示（sweep 前的过渡态）
        tokens.revoke("tk-1").unwrap();
        assert_eq!(grants.active(&tokens).len(), 1);
        let removed = grants.remove_by_token("tk-1").unwrap();
        assert_eq!(removed, vec!["peerA".to_string()]);
        assert_eq!(grants.active(&tokens).len(), 1);
    }

    /// CLI revoke → serve 端 sweep 连带撤销链（PF 4.6.3：grants→allow→verified 复位）
    #[test]
    fn sweep_removes_stale_grants_after_revoke() {
        let dir = tmp_path("sweep");
        let mut cfg = crate::config::NodeConfig::default();
        cfg.auth.tokens_file = Some(dir.join("tokens.toml"));
        cfg.allow_file = Some(dir.join("allow.toml"));
        let st = AuthState::new(&cfg, &libp2p::PeerId::random()).unwrap();
        let (rec, _) = st.tokens.lock().expect("poisoned").create("x", false, 3600, None).unwrap();
        st.grants.lock().expect("poisoned").upsert("peerA", &rec.id, 0, false).unwrap();
        st.verified.mark("peerA");
        // 模拟 CLI token revoke（独立进程只删 tokens.toml 记录）
        st.tokens.lock().expect("poisoned").revoke(&rec.id).unwrap();
        let hit = st.sweep_expired();
        assert_eq!(hit, vec!["peerA".to_string()], "stale grant 应被连带撤销");
        assert!(!st.verified.is_verified("peerA"), "verified 须复位");
        assert!(
            st.grants.lock().expect("poisoned").active(&st.tokens.lock().expect("poisoned")).is_empty(),
            "grants 应清空"
        );
        // 二次 sweep 幂等
        assert!(st.sweep_expired().is_empty());
    }

    #[test]
    fn rate_limiter_bans_after_five_failures() {
        let rl = RateLimiter::default();
        assert!(!rl.is_banned("peerX"));
        for _ in 0..RATE_LIMIT_MAX {
            rl.record_failure("peerX");
        }
        assert!(rl.is_banned("peerX"));
        rl.clear("peerX");
        assert!(!rl.is_banned("peerX"));
    }

    #[tokio::test]
    async fn verified_set_wait_and_mark() {
        let vs = std::sync::Arc::new(VerifiedSet::default());
        let vs2 = vs.clone();
        let waiter = tokio::spawn(async move { vs2.wait("peerV", Duration::from_secs(2)).await });
        // 略等 waiter 进入等待态后 mark 唤醒
        tokio::time::sleep(Duration::from_millis(50)).await;
        vs.mark("peerV");
        assert!(waiter.await.unwrap().is_ok());
        assert!(vs.is_verified("peerV"));
        vs.clear("peerV");
        assert!(!vs.is_verified("peerV"));
        // 超时路径
        assert!(vs.wait("peerW", Duration::from_millis(100)).await.is_err());
    }

    #[test]
    fn envelope_serde_roundtrip() {
        let req = AuthRequest {
            id: "a1b2c3d4e5f60708".into(),
            token: "secret".into(),
            capabilities: vec!["/peercap/cast/1.0.0".into()],
            grant_brief: Vec::new(),
        };
        let s = serde_json::to_string(&req).unwrap();
        let back: AuthRequest = serde_json::from_str(&s).unwrap();
        assert_eq!(back.token, "secret");
        assert_eq!(back.capabilities, vec!["/peercap/cast/1.0.0"]);
        assert!(back.grant_brief.is_empty(), "空简报须省略（serde 空省略）");
        // 旧对端兼容：无 capabilities/grant_brief 字段的 JSON 反序列化为空集（PF v1.7/v2.0.1 握手扩展）
        let legacy: AuthRequest = serde_json::from_str(r#"{"id":"a1b2c3d4e5f60708","token":"secret"}"#).unwrap();
        assert!(legacy.capabilities.is_empty());
        assert!(legacy.grant_brief.is_empty());
        // 简报行：非 None 字段序列化、None 字段省略、原样还原
        let brief = vec![GrantBrief {
            proto: "cast".into(),
            target: "*".into(),
            usage_ttl: Some(7200),
            usage_start: None,
            share_ttl: None,
            share_expires_at: Some(1_732_857_600),
        }];
        let req2 = AuthRequest {
            id: "a1b2c3d4e5f60708".into(),
            token: "secret".into(),
            capabilities: Vec::new(),
            grant_brief: brief.clone(),
        };
        let s2 = serde_json::to_string(&req2).unwrap();
        assert!(s2.contains(r#""usage_ttl":7200"#) && !s2.contains("usage_start"), "None 字段须省略");
        let back2: AuthRequest = serde_json::from_str(&s2).unwrap();
        assert_eq!(back2.grant_brief, brief);
        let ok = AuthResponse { ok: true, error: None, capabilities: vec!["/peercap/chat/1.0.0".into()], grant_brief: Vec::new() };
        let s = serde_json::to_string(&ok).unwrap();
        assert!(!s.contains("error"));
        assert!(s.contains("/peercap/chat/1.0.0"));
        let err: AuthResponse = serde_json::from_str(r#"{"ok":false,"error":"AUTH-001"}"#).unwrap();
        assert_eq!(err.error.unwrap(), AUTH_ERR_BAD_TOKEN);
        assert!(err.capabilities.is_empty(), "旧响应无 capabilities 须兼容为空集");
        assert!(err.grant_brief.is_empty(), "旧响应无 grant_brief 须兼容为空集");
    }

    #[test]
    fn peer_caps_note_and_query() {
        let dir = std::env::temp_dir().join(format!("fabric-auth-caps-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let mut cfg = crate::config::NodeConfig::default();
        cfg.auth.tokens_file = Some(dir.join("tokens.toml"));
        cfg.allow_file = Some(dir.join("allow.toml"));
        let st = AuthState::new(&cfg, &libp2p::PeerId::random()).unwrap();
        // 旧对端（空集）登记不覆盖既有值
        st.note_peer_caps("peerCapA", vec!["/peercap/cast/1.0.0".into()]);
        st.note_peer_caps("peerCapA", vec![]);
        assert_eq!(st.peer_caps_of("peerCapA"), vec!["/peercap/cast/1.0.0"]);
        // 重复握手幂等覆盖
        st.note_peer_caps("peerCapA", vec!["/peercap/chat/1.0.0".into(), "/peercap/cast/1.0.0".into()]);
        assert_eq!(st.peer_caps_of("peerCapA").len(), 2);
        // 未握手对端返回空集
        assert!(st.peer_caps_of("peerCapB").is_empty());
    }

    #[test]
    fn grant_brief_for_filters_by_peer_and_carries_first_use() {
        let dir = std::env::temp_dir().join(format!("fabric-auth-brief-{}", std::process::id()));
        // 先清残留：pid 可复用，上次运行留下的 allow.toml 会混入条目污染计数断言
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let mut cfg = crate::config::NodeConfig::default();
        cfg.auth.tokens_file = Some(dir.join("tokens.toml"));
        cfg.allow_file = Some(dir.join("allow.toml"));
        let st = AuthState::new(&cfg, &libp2p::PeerId::random()).unwrap();
        // 登记：peerA 精确条目 + 通配条目 + 他端条目（各带 usage_ttl=100；通配带 share_ttl）
        {
            let mut view = st.allow_view.write().expect("poisoned");
            view.add(
                AllowEntry::new("peerCapA", "/peercap/tcp/1.0.0")
                    .with_target("127.0.0.1:1")
                    .with_usage_ttl(100),
            );
            view.add(
                AllowEntry::new("*", "/peercap/tcp/1.0.0")
                    .with_target("*")
                    .with_usage_ttl(200)
                    .with_share_ttl(600),
            );
            view.add(
                AllowEntry::new("peerCapOther", "/peercap/tcp/1.0.0")
                    .with_target("127.0.0.1:2")
                    .with_usage_ttl(300),
            );
        }
        // 未首用：面向 peerCapA 的简报 = 精确条目 + 通配条目（他端条目不泄漏），usage_start 缺省
        let brief = st.grant_brief_for("peerCapA");
        assert_eq!(brief.len(), 2, "仅 peer 精确命中 + '*' 通配命中入简报");
        assert!(brief.iter().all(|b| b.usage_start.is_none()));
        assert_eq!(brief[0].usage_ttl, Some(100));
        assert_eq!(brief[1].usage_ttl, Some(200));
        assert_eq!(brief[1].share_ttl, Some(600));
        // peerCapOther 的简报 = '*' 通配条目 + 其精确条目（peerCapA 精确条目不入简报；
        // grant_brief_for 契约：'通配命中所有对端'）
        let other = st.grant_brief_for("peerCapOther");
        assert_eq!(other.len(), 2);
        assert_eq!(other[0].usage_ttl, Some(200), "'*' 通配条目命中所有对端");
        assert_eq!(other[1].usage_ttl, Some(300));
        // 首用后：简报携带该对端首用墙钟（admit_at 注入时刻 1000）
        // params 带目标参数：精确条目（target=127.0.0.1:1）与 '*' 通配条目同时命中，均记账
        let req = fabric_convert::gate::StreamRequest {
            peer: fabric_convert::peer::PeerId::new("peerCapA"),
            proto: "/peercap/tcp/1.0.0".into(),
            op: None,
            params: "127.0.0.1:1".into(),
        };
        {
            let view = st.allow_view.read().expect("poisoned");
            assert_eq!(view.admit_at(&req, 1000), GateDecision::Allow);
        }
        let brief = st.grant_brief_for("peerCapA");
        let starts: Vec<Option<u64>> = brief.iter().map(|b| b.usage_start).collect();
        assert_eq!(starts, vec![Some(1000), Some(1000)], "两个命中条目均按该对端首用记账");
    }

    #[test]
    fn peer_grants_note_and_query() {
        let dir = std::env::temp_dir().join(format!("fabric-auth-grants-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let mut cfg = crate::config::NodeConfig::default();
        cfg.auth.tokens_file = Some(dir.join("tokens.toml"));
        cfg.allow_file = Some(dir.join("allow.toml"));
        let st = AuthState::new(&cfg, &libp2p::PeerId::random()).unwrap();
        let brief = vec![GrantBrief {
            proto: "cast".into(),
            target: "*".into(),
            usage_ttl: Some(7200),
            usage_start: Some(1000),
            share_ttl: None,
            share_expires_at: None,
        }];
        // 旧对端（空集）登记不覆盖既有值（与 peer_caps 同口径）
        st.note_peer_grants("peerGrantsA", brief.clone());
        st.note_peer_grants("peerGrantsA", Vec::new());
        assert_eq!(st.peer_grants_of("peerGrantsA"), brief);
        // 重复握手幂等覆盖
        st.note_peer_grants("peerGrantsA", vec![GrantBrief {
            proto: "chat".into(),
            target: "*".into(),
            usage_ttl: None,
            usage_start: None,
            share_ttl: None,
            share_expires_at: None,
        }]);
        assert_eq!(st.peer_grants_of("peerGrantsA").len(), 1);
        assert_eq!(st.peer_grants_of("peerGrantsA")[0].proto, "chat");
        // 未握手对端返回空集
        assert!(st.peer_grants_of("peerGrantsB").is_empty());
    }
}
