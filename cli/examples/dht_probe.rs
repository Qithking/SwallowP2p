//! 临时探针（用后删）：验证对端 record 是否已发布到公共 DHT。
//! 用法：RUST_LOG=fabric_node=info cargo run -p fabric-cli --example dht_probe -- <目标short_id>
use std::time::Duration;

use fabric::{FabricNode, NodeConfig, Registry};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut cfg = NodeConfig::default();
    cfg.quic_port = 4003;
    cfg.tcp_port = 4004;
    cfg.ipc_sock = Some(std::path::PathBuf::from("/tmp/fabric-probe-ipc.sock"));
    let (node, _events) = FabricNode::new(cfg, None, Registry::new())?;
    let self_short = fabric::short_id_of(&node.peer_id())
        .ok_or_else(|| anyhow::anyhow!("short_id 派生失败"))?;
    println!("probe short_id: {self_short}");

    tokio::time::sleep(Duration::from_secs(15)).await;
    node.dht_lookup(&self_short).await?;
    tokio::time::sleep(Duration::from_secs(12)).await;
    let self_hit = node.known_peers().get(&node.peer_id()).map(|a| a.len()).unwrap_or(0);
    println!("自查询命中地址数: {self_hit}");

    if let Some(target) = std::env::args().nth(1) {
        node.dht_lookup(&target).await?;
        tokio::time::sleep(Duration::from_secs(15)).await;
        let known = node.known_peers();
        let hit = known
            .iter()
            .find(|(pid, _)| fabric::short_id_of(pid).as_deref() == Some(target.as_str()));
        match hit {
            Some((pid, addrs)) => println!("目标命中！PeerId={pid} 地址={addrs:?}"),
            None => println!("目标未命中（对端 record 不在公共 DHT）"),
        }
    }
    Ok(())
}
