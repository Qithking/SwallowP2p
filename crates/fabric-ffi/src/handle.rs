//! 句柄表（FR-BIND-08 三机制之一）：Rust 对象 ↔ u64 句柄
//!
//! C 侧只见 u64；悬垂句柄返回 FFI_ERR_BAD_HANDLE；显式 release 成对出现
//! （registry_free / node_shutdown / session_close；轻句柄统一 ffi_handle_free）。
//! 句柄单调递增不复用，杜绝 ID 复用悬垂。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use fabric::{CastHub, FabricError, FabricNode, FeedbackSlot, FrameSink, Registry};
use tokio::sync::{mpsc, Notify};
use tokio::task::JoinHandle;

use crate::blockstream::{BlockRecvEntry, BlockSendEntry};
use crate::cast::{CastHubEntry, CastPump};
use crate::codec::DecoderEntry;
use crate::error::{boundary, fabric_err, set_last_error, FFI_ERR_BAD_HANDLE, FFI_OK};
use crate::session::{SessionBody, SessionEntry, SessionWriter};

/// 节点句柄条目：节点本体 + 事件泵停机通知 + 泵 join 句柄
pub(crate) struct NodeEntry {
    pub node: Arc<FabricNode>,
    /// 事件泵停机通知（shutdown 时 notify_one，permit 存储语义保证必达；泵 select 两路退出）
    pub stop: Arc<Notify>,
    pub pump: Mutex<Option<JoinHandle<()>>>,
}

/// 句柄条目
// SessionEntry 直存（~264B）：句柄表条目非热路径，Box 化反增堆分配（clippy::large_enum_variant 豁免）
#[allow(clippy::large_enum_variant)]
pub(crate) enum Entry {
    Node(NodeEntry),
    /// 转换器注册表（FabricNode::new 消费后移除条目；converter 注册走 registry_register）
    Registry(Registry),
    /// 会话（open_tunnel 消费端 / converter open 提供端；专用释放 = session_close）
    Session(SessionEntry),
    /// 流式帧解码器（读侧跨调用半包缓冲）
    Decoder(Arc<DecoderEntry>),
    /// 断点续传存储（blockstream）
    ResumeStore(Arc<dyn fabric::ResumeStore>),
    /// 块流发送任务（send_file 后台任务 + 管道写半部）
    BlockSend(Arc<BlockSendEntry>),
    /// 块流接收任务（recv_file 后台任务 + 管道读半部）
    BlockRecv(Arc<BlockRecvEntry>),
    /// cast 本地共享面（hub 本体 + 回调泵集合）
    CastHub(CastHubEntry),
    /// cast provider 帧下沉
    CastSink(Arc<FrameSink>),
    /// cast viewer 反馈槽
    CastSlot(FeedbackSlot),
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

    /// 移除任意条目（registry_free / 各收尾路径用）
    pub fn remove(&self, h: u64) -> Option<Entry> {
        self.inner.lock().expect("poisoned").remove(&h)
    }

    /// 测试专用：条目计数（泄漏断言用 before/after 相对比较）
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.inner.lock().expect("poisoned").len()
    }

    // ---------- 批次 1 数据面访问器 ----------

    /// 注册转换器桥（重名拒绝 = 正数段；悬垂/类型不符 = BAD_HANDLE）
    pub fn registry_register(&self, h: u64, c: Arc<dyn fabric::Converter>) -> Result<(), i32> {
        let mut g = self.inner.lock().expect("poisoned");
        match g.get_mut(&h) {
            Some(Entry::Registry(r)) => r.register(c).map_err(fabric_err),
            _ => Err(FFI_ERR_BAD_HANDLE),
        }
    }

    /// 会话写桥（仅泵模式；流模式 None——RawIo 的 writer 由 recv_file 消费）
    pub fn session_writer(&self, h: u64) -> Option<SessionWriter> {
        match self.inner.lock().expect("poisoned").get(&h) {
            Some(Entry::Session(s)) => match &s.body {
                SessionBody::Pumped { writer } => Some(writer.clone()),
                SessionBody::RawIo(_) => None,
            },
            _ => None,
        }
    }

    /// 取走会话条目（ffi_session_close 消费；其他类型放回 = None）
    pub fn take_session(&self, h: u64) -> Option<SessionEntry> {
        let mut g = self.inner.lock().expect("poisoned");
        match g.remove(&h) {
            Some(Entry::Session(s)) => Some(s),
            other => {
                if let Some(e) = other {
                    g.insert(h, e);
                }
                None
            }
        }
    }

    /// 会话条目引用访问（violation 上报；f 在表锁内执行，不得再触句柄表）
    pub fn with_session<T>(&self, h: u64, f: impl FnOnce(&SessionEntry) -> T) -> Option<T> {
        self.inner.lock().expect("poisoned").get(&h).and_then(|e| match e {
            Entry::Session(s) => Some(f(s)),
            _ => None,
        })
    }

    /// 取走流模式会话（io 完整交出，供 recv_file 消费）；
    /// 泵模式 / 类型不符 = None（放回，句柄语义不破坏）
    pub fn take_raw_io_session(&self, h: u64) -> Option<RawIoTaken> {
        let mut g = self.inner.lock().expect("poisoned");
        match g.remove(&h) {
            Some(Entry::Session(s)) => match s.body {
                SessionBody::RawIo(io) => Some(RawIoTaken { io, close_tx: s.close_tx }),
                body => {
                    g.insert(h, Entry::Session(SessionEntry { body, ctx: s.ctx, close_tx: s.close_tx }));
                    None
                }
            },
            other => {
                if let Some(e) = other {
                    g.insert(h, e);
                }
                None
            }
        }
    }

    /// 取流式解码器（悬垂 = None）
    pub fn decoder(&self, h: u64) -> Option<Arc<DecoderEntry>> {
        match self.inner.lock().expect("poisoned").get(&h) {
            Some(Entry::Decoder(d)) => Some(d.clone()),
            _ => None,
        }
    }

    /// 取续传存储克隆（悬垂 = None）
    pub fn resume_store(&self, h: u64) -> Option<Arc<dyn fabric::ResumeStore>> {
        match self.inner.lock().expect("poisoned").get(&h) {
            Some(Entry::ResumeStore(s)) => Some(s.clone()),
            _ => None,
        }
    }

    /// 取块流发送任务条目（悬垂 = None）
    pub fn block_send(&self, h: u64) -> Option<Arc<BlockSendEntry>> {
        match self.inner.lock().expect("poisoned").get(&h) {
            Some(Entry::BlockSend(e)) => Some(e.clone()),
            _ => None,
        }
    }

    /// 取块流接收任务条目（悬垂 = None）
    pub fn block_recv(&self, h: u64) -> Option<Arc<BlockRecvEntry>> {
        match self.inner.lock().expect("poisoned").get(&h) {
            Some(Entry::BlockRecv(e)) => Some(e.clone()),
            _ => None,
        }
    }

    /// 取走任务 join（wait 一次性消费；send/recv 两类任一匹配）
    pub fn job_join(&self, h: u64) -> Option<JoinHandle<Result<(), FabricError>>> {
        let mut g = self.inner.lock().expect("poisoned");
        match g.get_mut(&h) {
            Some(Entry::BlockSend(e)) => e.join.lock().expect("poisoned").take(),
            Some(Entry::BlockRecv(e)) => e.join.lock().expect("poisoned").take(),
            _ => None,
        }
    }

    /// 取任务进度泵停机通知（wait/abort 后停推）
    pub fn job_pstop(&self, h: u64) -> Option<Arc<Notify>> {
        match self.inner.lock().expect("poisoned").get(&h) {
            Some(Entry::BlockSend(e)) => Some(e.pstop.clone()),
            Some(Entry::BlockRecv(e)) => Some(e.pstop.clone()),
            _ => None,
        }
    }

    /// 取任务强制中止通知（send_file/recv_file 按各自周期感知）
    pub fn job_abort(&self, h: u64) -> Option<Arc<Notify>> {
        match self.inner.lock().expect("poisoned").get(&h) {
            Some(Entry::BlockSend(e)) => Some(e.abort.clone()),
            Some(Entry::BlockRecv(e)) => Some(e.abort.clone()),
            _ => None,
        }
    }

    /// 取 cast hub 克隆（悬垂 = None）
    pub fn cast_hub(&self, h: u64) -> Option<Arc<CastHub>> {
        match self.inner.lock().expect("poisoned").get(&h) {
            Some(Entry::CastHub(e)) => Some(e.hub.clone()),
            _ => None,
        }
    }

    /// cast 回调泵注册（hub 条目泵集合；释放时统一停）
    pub fn cast_hub_push_pump(&self, h: u64, p: CastPump) -> bool {
        match self.inner.lock().expect("poisoned").get_mut(&h) {
            Some(Entry::CastHub(e)) => {
                e.pumps.lock().expect("poisoned").push(p);
                true
            }
            _ => false,
        }
    }

    /// 取 cast sink（悬垂 = None）
    pub fn cast_sink(&self, h: u64) -> Option<Arc<FrameSink>> {
        match self.inner.lock().expect("poisoned").get(&h) {
            Some(Entry::CastSink(s)) => Some(s.clone()),
            _ => None,
        }
    }

    /// 取反馈槽克隆（悬垂 = None）
    pub fn cast_slot(&self, h: u64) -> Option<FeedbackSlot> {
        match self.inner.lock().expect("poisoned").get(&h) {
            Some(Entry::CastSlot(s)) => Some(s.clone()),
            _ => None,
        }
    }
}

/// 流模式会话取走物（io + 停机通道；io 耗尽后须通知 converter open 收尾）
pub(crate) struct RawIoTaken {
    pub io: fabric::SessionIo,
    pub close_tx: mpsc::Sender<()>,
}

pub(crate) static HANDLES: LazyLock<HandleMap> = LazyLock::new(HandleMap::new);

/// 测试专用：句柄表串行锁（泄漏断言 before/after 必须独占窗口，防并行测试污染计数）
#[cfg(test)]
pub static TEST_GUARD: Mutex<()> = Mutex::new(());

/// 统一轻句柄释放（decoder / resume_store / job / sink / slot / hub）。
/// node / registry / session 有专用释放路径（ffi_node_shutdown / ffi_registry_free /
/// ffi_session_close），经本函数释放 = BAD_HANDLE；悬垂句柄 = BAD_HANDLE。
#[no_mangle]
pub extern "C" fn ffi_handle_free(h: u64) -> i32 {
    boundary(|| {
        let mut g = HANDLES.inner.lock().expect("poisoned");
        match g.get_mut(&h) {
            Some(Entry::Node(_)) | Some(Entry::Registry(_)) | Some(Entry::Session(_)) => {
                set_last_error("该句柄类型有专用释放函数（node_shutdown / registry_free / session_close）");
                FFI_ERR_BAD_HANDLE
            }
            // cast hub：停全部回调泵（notify_one permit 必达 + 取消任务），随后移除
            Some(Entry::CastHub(e)) => {
                for p in e.pumps.lock().expect("poisoned").drain(..) {
                    p.stop.notify_one();
                    p.join.abort();
                }
                g.remove(&h);
                FFI_OK
            }
            // 发送任务：停进度泵 + 取消任务（io 随 drop 关闭，隧道一并拆除）
            Some(Entry::BlockSend(e)) => {
                e.pstop.notify_one();
                if let Some(j) = e.join.lock().expect("poisoned").take() {
                    j.abort();
                }
                g.remove(&h);
                FFI_OK
            }
            // 接收任务：停进度泵 + 温和通知中止（不取消任务——提供端场景任务须
            // 走完 close_tx 通知 converter open 收尾，强取消会悬挂 open 等待）
            Some(Entry::BlockRecv(e)) => {
                e.pstop.notify_one();
                e.abort.notify_one();
                g.remove(&h);
                FFI_OK
            }
            // 其余轻句柄：直接移除（Rust drop 承接资源回收）
            Some(_) => {
                g.remove(&h);
                FFI_OK
            }
            None => FFI_ERR_BAD_HANDLE,
        }
    })
}
