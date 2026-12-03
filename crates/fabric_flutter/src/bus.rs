//! 进程级事件总线（批次②）：converter 会话循环 → broadcast 多订阅者。
//!
//! chat/fs 转换器在会话循环内产生事件，publish 到泛型总线；Dart 侧经
//! subscribe_chat_events / subscribe_transfer_events 独立线程转发，测试与
//! Rust 内部消费经 subscribe_chat_bus / subscribe_transfer_bus 拿原始 Receiver。

/// 泛型广播总线（publish 无订阅者时静默丢弃，语义同 api::EventBus）
pub struct Bus<T> {
    tx: tokio::sync::broadcast::Sender<T>,
}

impl<T: Clone> Bus<T> {
    pub fn new(capacity: usize) -> Self {
        let (tx, _rx) = tokio::sync::broadcast::channel(capacity);
        Self { tx }
    }

    /// 新开独立订阅者（各自缓冲互不影响）
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<T> {
        self.tx.subscribe()
    }

    /// 发布事件（无订阅者 / 缓冲满时 send 返回 Err，忽略即可）
    pub fn publish(&self, event: T) {
        let _ = self.tx.send(event);
    }
}
