//! fabric_flutter —— PeerFabric 基座 FFI 绑定（FR-BIND-01：FRB 注解层 + 全局单节点）
//!
//! 消费者（Swallowdesk 等）只依赖本 crate 与其生成的 Dart 包；
//! Rust 侧仅依赖 fabric facade（FR-BIND-06：禁止触及 fabric-node / fabric-convert 内部）。

pub mod api;
pub mod cast;
mod bus;
pub mod chat;
pub mod files;
mod frb_generated; /* AUTO INJECTED BY flutter_rust_bridge. This line may not be accurate, and you can change it according to your needs. */
