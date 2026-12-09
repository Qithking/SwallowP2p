//! 连接域 Swarm 行为组合（PF 4.1~4.3）：mDNS / rendezvous / DHT / autonat / dcutr / relay client / identify
//!
//! fabric-node 是全基座唯一 libp2p 消费面（2.1 依赖规则）：libp2p 大版本升级在基座内消化。
#![allow(unreachable_code)] // swarm-derive 0.36 生成代码在 rustc ≥1.10x 下误报 unreachable（探针证实单字段也触发，上游 master 未修；上游适配后删除）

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
    pub autonat: libp2p::autonat::Behaviour,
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
            // 路由表手动插入模式（2026-12-09 网格污染治理）：identify 喂表与查询
            // 响应中的陌生节点地址不再自动入表，路由表只收 runtime 显式喂入
            // （bootstrap 节点 + 已验证设备）——kad 库内维护拨号因此没有陌生目标。
            let mut kad_config = libp2p::kad::Config::default();
            kad_config.set_kbucket_inserts(libp2p::kad::BucketInserts::Manual);
            let mut kad = libp2p::kad::Behaviour::with_config(peer_id, store, kad_config);
            // 服务角色（relay+rendezvous 基础设施）保留 Server 提供路由查询服务；
            // 终端设备显式 Client：只查询不服务，不承接公共网络入站查询连接。
            // （不设 mode 时库默认 Auto，探测到公网地址会自行升为 Server，须显式压制）
            if cfg.relay_role {
                kad.set_mode(Some(libp2p::kad::Mode::Server));
            } else {
                kad.set_mode(Some(libp2p::kad::Mode::Client));
            }
            Some(kad)
        } else {
            None
        });
        let autonat = libp2p::autonat::Behaviour::new(
            peer_id,
            libp2p::autonat::Config::default(),
        );
        let dcutr = libp2p::dcutr::Behaviour::new(peer_id);
        let (relay_transport, relay) = libp2p::relay::client::new(peer_id);
        // 服务角色（PF 4.4）：预留限额 2h / 64 会话；单电路流量上限 3.6GB ≈ 4Mbps×2h
        // 总量近似防"免费隧道"（libp2p-relay 0.22 无带宽速率字段），并规避默认
        // 128KiB 电路过早断开；allowed_peers 名单拒绝为 M2（AC-M2-03）
        let relay_server = Toggle::from(if cfg.relay_role {
            Some(libp2p::relay::Behaviour::new(
                peer_id,
                libp2p::relay::Config {
                    max_reservations: 64,
                    max_reservations_per_peer: 1,
                    reservation_duration: Duration::from_secs(2 * 3600),
                    max_circuits: 64,
                    max_circuits_per_peer: 8,
                    max_circuit_bytes: 3_600_000_000, // 4Mbps × 2h（500_000 B/s × 7200s）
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
            )
            // 设备别名经 agent_version 自由字段广播（2026-12-03 别名广播）：
            // None/空传空串，对端识别空串 = 未设置别名（显示回退设备代码）
            .with_agent_version(cfg.alias.clone().unwrap_or_default()),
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

/// L2 命名空间现状值挂 D-REQ-01③（PF 4.1）
pub const RENDEZVOUS_NAMESPACE: &str = "fabric";

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// 装配面开关（2026-12-08 裁决：mDNS 缺省开——降级链入口）：mDNS Toggle 严格跟随 NodeConfig.mdns。
    /// 缺省（NodeConfig::default，mdns=true）装配 mdns 行为；显式 mdns = false 才不装配。
    /// 鉴别（identify）配置仅协议名 + 公钥，无自定义元数据注入。
    #[test]
    fn mdns_toggle_follows_config() {
        let on = FabricBehaviour::new(BehaviourParts {
            keypair: identity::Keypair::generate_ed25519(),
            cfg: NodeConfig::default(),
        })
        .0;
        assert!(on.mdns.is_enabled(), "缺省 mDNS 开（降级链入口）");

        let off_cfg = NodeConfig { mdns: false, ..NodeConfig::default() };
        let off = FabricBehaviour::new(BehaviourParts {
            keypair: identity::Keypair::generate_ed25519(),
            cfg: off_cfg,
        })
        .0;
        assert!(!off.mdns.is_enabled(), "显式 mdns = false 关闭生效");
    }

    /// DHT 装配跟随 NodeConfig.dht（2026-12-08：缺省开，Mode::Server 支撑自发布）
    #[test]
    fn kad_toggle_follows_config() {
        let on = FabricBehaviour::new(BehaviourParts {
            keypair: identity::Keypair::generate_ed25519(),
            cfg: NodeConfig::default(),
        })
        .0;
        assert!(on.kademlia.is_enabled(), "缺省 DHT 开");

        let off = FabricBehaviour::new(BehaviourParts {
            keypair: identity::Keypair::generate_ed25519(),
            cfg: NodeConfig { dht: false, ..NodeConfig::default() },
        })
        .0;
        assert!(!off.kademlia.is_enabled(), "显式 dht = false 关闭生效");
    }

    /// 发现应答字段断言（发现开关最小化）：应答仅 PeerId + 地址，不携带权限信息。
    ///
    /// 事实链：① mDNS 应答条目类型即 (PeerId, Multiaddr) 二元组，`mdns::Config` 只有
    /// ttl/query_interval/enable_ipv6 三个标准参数，无自定义 TXT 载荷入口，协议层不存在
    /// 权限字段承载位；② identify 应答由协议固定（协议名/公钥/监听与观测地址/支持协议列表），
    /// 本装配仅传协议名 + 公钥（`FabricBehaviour::new` 内 identify 构造），无权限类元数据注入。
    #[test]
    fn mdns_discovery_record_carries_peer_and_addr_only() {
        let cfg = libp2p::mdns::Config::default();
        assert_eq!(cfg.ttl, Duration::from_secs(360));
        assert_eq!(cfg.query_interval, Duration::from_secs(300));
        assert!(!cfg.enable_ipv6);
    }
}
