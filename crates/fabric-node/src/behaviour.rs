//! 连接域 Swarm 行为组合（PF 4.1~4.3）：mDNS / rendezvous / DHT / autonat / dcutr / relay client / identify
//!
//! fabric-node 是全基座唯一 libp2p 消费面（2.1 依赖规则）：libp2p 大版本升级在基座内消化。

use std::time::Duration;

use libp2p::identity;
use libp2p::swarm::behaviour::toggle::Toggle;
use libp2p::swarm::NetworkBehaviour;

use crate::config::NodeConfig;

/// 组合行为（derive 宏生成 NetworkBehaviour 实现）。
/// 可选行为用 Toggle 承载（swarm-derive 0.36 不支持 Option 字段）。
#[derive(NetworkBehaviour)]
pub struct FabricBehaviour {
    /// 子流多路复用门面（FR-SESS-01：协议名即转换器注册名）
    pub stream: libp2p_stream::Behaviour,
    /// L1 同网段零配置发现（FR-CONN-01）
    pub mdns: Toggle<libp2p::mdns::tokio::Behaviour>,
    /// L2 跨网段登记点（FR-CONN-01；rendezvous client 侧）
    pub rendezvous: libp2p::rendezvous::client::Behaviour,
    /// L3 Kademlia DHT（可选，默认关闭；FR-CONN-01）
    pub kademlia: Toggle<libp2p::kad::Behaviour<libp2p::kad::store::MemoryStore>>,
    /// NAT 状态探测（FR-CONN-04：autonat 定期探测）
    pub autonat: Toggle<libp2p::autonat::Behaviour>,
    /// 打洞升级（FR-CONN-05：dcutr 打洞，失败保持中继）
    pub dcutr: libp2p::dcutr::Behaviour,
    /// 中继回退（FR-CONN-05：relay client，中继只见密文）
    pub relay: libp2p::relay::client::Behaviour,
    /// relay 服务角色（PF 4.4：relay_role=true 时启用；预留限额 2h/4Mbps/64 会话）
    pub relay_server: Toggle<libp2p::relay::Behaviour>,
    /// rendezvous 登记点服务角色（PF 4.4：随 relay 角色一并拉起）
    pub rendezvous_server: Toggle<libp2p::rendezvous::server::Behaviour>,
    pub identify: libp2p::identify::Behaviour,
    pub ping: libp2p::ping::Behaviour,
}

/// 行为装配（键名与 PF 4.5 参数总表一致）
pub struct BehaviourParts {
    pub keypair: identity::Keypair,
    pub cfg: NodeConfig,
}

impl FabricBehaviour {
    pub fn new(parts: BehaviourParts) -> (Self, libp2p::relay::client::Transport) {
        let BehaviourParts { keypair, cfg } = parts;
        let peer_id = keypair.public().to_peer_id();

        let stream = libp2p_stream::Behaviour::new();
        let mdns = Toggle::from(if cfg.mdns {
            Some(
                libp2p::mdns::tokio::Behaviour::new(
                    libp2p::mdns::Config::default(),
                    peer_id,
                )
                .expect("mdns"),
            )
        } else {
            None
        });
        let rendezvous = libp2p::rendezvous::client::Behaviour::new(keypair.clone());
        let kademlia = Toggle::from(if cfg.dht {
            let store = libp2p::kad::store::MemoryStore::new(peer_id);
            let mut kad = libp2p::kad::Behaviour::new(peer_id, store);
            kad.set_mode(Some(libp2p::kad::Mode::Server));
            Some(kad)
        } else {
            None
        });
        let autonat = Toggle::from(Some(libp2p::autonat::Behaviour::new(
            peer_id,
            libp2p::autonat::Config::default(),
        )));
        let dcutr = libp2p::dcutr::Behaviour::new(peer_id);
        let (relay_transport, relay) = libp2p::relay::client::new(peer_id);
        // 服务角色（PF 4.4）：预留限额 2h / 4Mbps / 64 会话；allowed_peers 名单拒绝为 M2（AC-M2-03）
        let relay_server = Toggle::from(if cfg.relay_role {
            Some(libp2p::relay::Behaviour::new(
                peer_id,
                libp2p::relay::Config {
                    max_reservations: 64,
                    max_reservations_per_peer: 1,
                    reservation_duration: Duration::from_secs(2 * 3600),
                    max_circuits: 64,
                    max_circuits_per_peer: 8,
                    ..Default::default()
                },
            ))
        } else {
            None
        });
        let rendezvous_server = Toggle::from(if cfg.relay_role {
            Some(libp2p::rendezvous::server::Behaviour::new(
                libp2p::rendezvous::server::Config::default(),
            ))
        } else {
            None
        });
        let identify = libp2p::identify::Behaviour::new(
            libp2p::identify::Config::new(
                "/fabric/id/1.0.0".to_string(),
                keypair.public(),
            ),
        );
        let ping = libp2p::ping::Behaviour::new(libp2p::ping::Config::new());

        let behaviour = Self {
            stream,
            mdns,
            rendezvous,
            kademlia,
            autonat,
            dcutr,
            relay,
            relay_server,
            rendezvous_server,
            identify,
            ping,
        };
        (behaviour, relay_transport)
    }
}

/// 协议名常量（九个注册表协议名中的自研八子集，M1 实际登记：echo 联调 + 转换器占位）
pub mod protos {
    use libp2p::StreamProtocol;
    /// M1 联调 echo 协议（AC-M1-01 互发 echo 流；非九类转换器，联调与测试专用）
    pub const ECHO: StreamProtocol = StreamProtocol::new("/peercap/echo/1.0.0");
}

/// echo 协议名字符串形式（注册表登记 / allow.toml 使用）
pub const ECHO_PROTO: &str = "/peercap/echo/1.0.0";

/// 隐藏通告（FR-CONN-02）参数占位：mDNS 服务类型现状值挂 D-REQ-01②（PF 4.1）
pub const MDNS_SERVICE: &str = "_p2p._udp.local.";
/// L2 命名空间现状值挂 D-REQ-01③（PF 4.1）
pub const RENDEZVOUS_NAMESPACE: &str = "fabric";
/// 打洞窗口（FR-CONN-05：punch 窗口 10s）
pub const PUNCH_WINDOW: Duration = Duration::from_secs(10);
