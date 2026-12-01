//! 绑定冒烟测试（plan 批次①步骤6）。
//!
//! R2 验证点：`FabricNode::new` 内部 `tokio::spawn` 需 runtime 上下文，
//! 本测试在 `#[tokio::test]` 环境下硬验证 init 全链路 + 长驻任务存活；
//! FRB async executor 结合在 AC-1（flutter run -d macos）实跑兜底。
//!
//! 端口 0 = 关闭双栈传输（FR-CONN-08）：冒烟只验证身份面/状态面/长驻任务，不占端口。

use fabric_flutter::api::{init_with_ports, peer_id, peers, short_id, status};

#[tokio::test]
async fn init_identity_status_smoke() {
    let dir = std::env::temp_dir().join(format!("fabric-bind-smoke-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    let info = init_with_ports(Some(dir.to_string_lossy().into_owned()), 0, 0)
        .await
        .expect("init 冒烟");
    assert!(!info.peer_id.is_empty(), "PeerId 非空");
    assert_eq!(
        info.short_id.len(),
        16,
        "短 id = SHA-256 前 8 字节 hex（16 字符）"
    );

    // 全局单节点读取面：short_id/peer_id/status/peers 与 init 返回一致
    assert_eq!(short_id(), info.short_id);
    assert_eq!(peer_id(), info.peer_id);
    let st = status().expect("status 可查");
    assert_eq!(st.peer_id, info.peer_id);
    assert_eq!(st.connections_active, 0);
    assert!(peers().expect("peers 可查").is_empty());

    // 长驻任务存活：事件循环 spawn 后不因无事件退出，稍候仍能查状态（无 panic）
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert_eq!(status().unwrap().peer_id, info.peer_id);

    // 幂等保护：重复 init 必须拒绝（全局单节点红线）
    let again = init_with_ports(Some(dir.to_string_lossy().into_owned()), 0, 0).await;
    assert!(again.is_err(), "重复 init 须报错");

    let _ = std::fs::remove_dir_all(&dir);
}
