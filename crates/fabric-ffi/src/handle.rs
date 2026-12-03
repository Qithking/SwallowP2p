//! 句柄表（FR-BIND-08 三机制之一）：Rust 对象 ↔ u64 句柄
//!
//! C 侧只见 u64；悬垂句柄返回 FFI_ERR_BAD_HANDLE；显式 release 成对出现
//! （registry_free / node_shutdown）。句柄单调递增不复用，杜绝 ID 复用悬垂。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use fabric::{FabricNode, Registry};
use tokio::task::JoinHandle;

/// 节点句柄条目：节点本体 + 事件泵停机通知 + 泵 join 句柄
pub(crate) struct NodeEntry {
    pub node: Arc<FabricNode>,
    /// 事件泵停机通知（shutdown 时 notify_waiters；泵 select 两路退出）
    pub stop: Arc<tokio::sync::Notify>,
    pub pump: Mutex<Option<JoinHandle<()>>>,
}

/// 句柄条目
pub(crate) enum Entry {
    Node(NodeEntry),
    /// 转换器注册表（FabricNode::new 消费后移除条目）
    Registry(Registry),
}

/// 全局句柄表（Mutex 保护；C ABI 调用频率低，锁竞争可忽略）
pub(crate) struct HandleMap {
    inner: Mutex<HashMap<u64, Entry>>,
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

impl HandleMap {
    pub fn new() -> Self {
        Self { inner: Mutex::new(HashMap::new()) }
    }

    /// 登记条目并分配句柄（不复用旧 ID）
    pub fn insert(&self, e: Entry) -> u64 {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        self.inner.lock().expect("poisoned").insert(id, e);
        id
    }

    /// 取节点克隆（句柄悬垂 / 类型不符 = None）
    pub fn node(&self, h: u64) -> Option<Arc<FabricNode>> {
        match self.inner.lock().expect("poisoned").get(&h) {
            Some(Entry::Node(n)) => Some(n.node.clone()),
            _ => None,
        }
    }

    /// 取节点条目（供 shutdown 拆泵）
    pub fn node_entry(&self, h: u64) -> Option<NodeEntry> {
        let mut g = self.inner.lock().expect("poisoned");
        match g.remove(&h) {
            Some(Entry::Node(n)) => Some(n),
            other => {
                // 类型不符：放回原位，句柄语义不破坏
                if let Some(e) = other {
                    g.insert(h, e);
                }
                None
            }
        }
    }

    /// 取走注册表（move 消费：FabricNode::new 拥有 Registry）
    pub fn take_registry(&self, h: u64) -> Option<Registry> {
        let mut g = self.inner.lock().expect("poisoned");
        match g.remove(&h) {
            Some(Entry::Registry(r)) => Some(r),
            other => {
                if let Some(e) = other {
                    g.insert(h, e);
                }
                None
            }
        }
    }

    /// 移除任意条目（registry_free 用）
    pub fn remove(&self, h: u64) -> Option<Entry> {
        self.inner.lock().expect("poisoned").remove(&h)
    }

    /// 句柄表是否已空（shutdown 断言用：防句柄泄漏）
    pub fn is_empty(&self) -> bool {
        self.inner.lock().expect("poisoned").is_empty()
    }
}

pub(crate) static HANDLES: LazyLock<HandleMap> = LazyLock::new(HandleMap::new);
