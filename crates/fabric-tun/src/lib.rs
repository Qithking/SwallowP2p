//! fabric-tun：PeerFabric L3 数据面（TunIp，实验，PF 6.10 / FR-CONV-10）
//!
//! 默认构建 = 纯逻辑层：稳定虚拟 IP 分配 / 接口命名 / 成员映射表——零设备依赖，任意平台可测。
//! 设备面（TUN 设备 + boringtun 封载 + 路由 + 残留治理 + 信号卸载）在 `device` feature 下交付，
//! 默认关闭（实验特性；桌面管理员 / CAP_NET_ADMIN / Android VpnService 权限）。
//!
//! PeerId 以字符串文本承载（与会话域 fabric-convert 口径一致：本 crate 不依赖上层 crate，避免依赖环）。

use std::collections::{BTreeMap, HashSet};
use std::net::Ipv4Addr;

pub mod error;
#[cfg(feature = "device")]
pub mod device;

pub use error::FabricTunError;

/// 盐前缀（FR-CONV-10 现状值，D-REQ-01⑤）
pub const SALT_PREFIX: &str = "peercap-tun:";
/// mesh 内网段（仅此段进 TUN，不劫持系统默认路由）
pub const MESH_CIDR: &str = "10.66.0.0/24";
/// TUN 接口 MTU（PF 6.10）
pub const TUN_MTU: u16 = 1280;
/// 接口名前缀（平台自适应澄清 2026-11-27：Linux/Windows 用；macOS 由内核分配 utun 名）
pub const IFACE_PREFIX: &str = "ftun-";
/// 接口名上限（Linux IFNAMSIZ 15 字符，不含结尾 NUL）
pub const IFNAME_MAX_LEN: usize = 15;
/// 可用主机槽位 10.66.0.2..=254（.0 网络 / .1 网关保留 / .255 广播）＝ 253 个
pub const SLOT_MIN: u8 = 2;
pub const SLOT_MAX: u8 = 254;
/// 冲突探测计数器上限（k=0..256 覆盖全部 253 槽位）
pub const PROBE_MAX: u32 = 256;

/// 主槽位（k=0）：`10.66.0.(BLAKE3("<盐前缀>:" + mesh_id + ":" + peer_id) 取模 253 + 2)`（FR-CONV-10 权威公式）。
/// 纯函数（输入仅静态字符串）：分配与成员加入顺序无关、成员退出不改变他端 IP。
pub fn stable_ip(mesh_id: &str, peer_id: &str) -> Ipv4Addr {
    Ipv4Addr::new(10, 66, 0, slot(mesh_id, peer_id, 0))
}

/// 哈希槽位：probe=0 为主槽位；冲突时计数器进哈希域二次哈希探测（FR-CONV-10）。
fn slot(mesh_id: &str, peer_id: &str, probe: u32) -> u8 {
    let mut h = blake3::Hasher::new();
    h.update(SALT_PREFIX.as_bytes());
    h.update(mesh_id.as_bytes());
    h.update(b":");
    h.update(peer_id.as_bytes());
    if probe > 0 {
        // 探测计数器以 ":" + u32 LE 追加进哈希域；probe=0 时不追加，主槽位公式与规格逐字一致
        h.update(b":");
        h.update(&probe.to_le_bytes());
    }
    let out = h.finalize();
    let n = u32::from_le_bytes(out.as_bytes()[..4].try_into().expect("前 4 字节切片"));
    (n % 253) as u8 + SLOT_MIN
}

/// 带冲突探测的单成员分配：主槽位被 `taken` 占用时计数器二次哈希，全部候选耗尽报 TUN-001。
/// 确定性：同一 (mesh_id, peer_id, taken) 恒得同一结果；集合级顺序无关由 [build_mapping] 的字典序保证。
pub fn assign_ip(
    mesh_id: &str,
    peer_id: &str,
    taken: &HashSet<Ipv4Addr>,
) -> Result<Ipv4Addr, FabricTunError> {
    for probe in 0..PROBE_MAX {
        let ip = Ipv4Addr::new(10, 66, 0, slot(mesh_id, peer_id, probe));
        if !taken.contains(&ip) {
            return Ok(ip);
        }
    }
    Err(FabricTunError::SlotsExhausted(mesh_id.to_string()))
}

/// 全量成员建表：按 peer_id 字典序逐个分配（先占者固定，同名次序即冲突仲裁），
/// 集合级与传入顺序无关；结果为权威映射表随上层成员名单分发（PF 6.10）——
/// 成员退出不重算他端：表是粘性权威，新成员加入时才对增量做 [assign_ip] 探测。
pub fn build_mapping(
    mesh_id: &str,
    peer_ids: &[&str],
) -> Result<BTreeMap<String, Ipv4Addr>, FabricTunError> {
    let mut sorted: Vec<&str> = peer_ids.to_vec();
    sorted.sort_unstable();
    if let Some(dup) = sorted.windows(2).find_map(|w| (w[0] == w[1]).then_some(w[0])) {
        return Err(FabricTunError::MemberDuplicated(dup.to_string()));
    }
    let mut taken = HashSet::with_capacity(sorted.len());
    let mut map = BTreeMap::new();
    for pid in sorted {
        let ip = assign_ip(mesh_id, pid, &taken)?;
        taken.insert(ip);
        map.insert(pid.to_string(), ip);
    }
    Ok(map)
}

/// 接口名（平台自适应，2026-11-27 澄清）：Linux/Windows `ftun-<mesh_id 前 10>` 恰 15 字符（IFNAMSIZ 合规）；
/// macOS 由内核分配 utun 名，device 层创建后以实际名记录映射。
pub fn iface_name(mesh_id: &str) -> String {
    let take = IFNAME_MAX_LEN - IFACE_PREFIX.len(); // 15 - 5 = 10
    format!("{IFACE_PREFIX}{}", mesh_id.chars().take(take).collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MESH: &str = "mesh01ab";
    const A: &str = "12D3KooWPeerAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    const B: &str = "12D3KooWPeerBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
    const C: &str = "12D3KooWPeerCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC";
    const D: &str = "12D3KooWPeerDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDD";

    /// AC-M3-04：顺序无关——同一成员集合任意排列，建表结果一致
    #[test]
    fn mapping_is_order_independent() {
        let canonical = build_mapping(MESH, &[A, B, C, D]).unwrap();
        let p1 = build_mapping(MESH, &[D, C, B, A]).unwrap();
        let p2 = build_mapping(MESH, &[B, D, A, C]).unwrap();
        let p3 = build_mapping(MESH, &[C, A, D, B]).unwrap();
        assert_eq!(canonical, p1);
        assert_eq!(canonical, p2);
        assert_eq!(canonical, p3);
    }

    /// AC-M3-04：退出不变——成员退出后他端 IP 不变（IP 只依赖自身身份，与成员集合无关）
    #[test]
    fn exit_does_not_shift_others() {
        let full = build_mapping(MESH, &[A, B, C, D]).unwrap();
        let after = build_mapping(MESH, &[A, B]).unwrap();
        assert_eq!(full.get(A), after.get(A));
        assert_eq!(full.get(B), after.get(B));
        // 纯函数性质：主槽位恒定
        assert_eq!(full.get(A), Some(&stable_ip(MESH, A)));
        assert_eq!(full.get(B), Some(&stable_ip(MESH, B)));
    }

    /// 权威公式：结果落在 10.66.0.2..=254（.0 网络 / .1 网关 / .255 广播保留）
    #[test]
    fn ip_in_mesh_range() {
        for i in 0..64u32 {
            let peer = format!("peer-{i}");
            let ip = stable_ip(MESH, &peer);
            let o = ip.octets();
            assert_eq!(&o[..3], &[10, 66, 0]);
            assert!((SLOT_MIN..=SLOT_MAX).contains(&o[3]));
        }
    }

    /// 冲突探测：主槽位被占让位到探测槽位；同 taken 输入恒定；探测结果仍落在网段内
    #[test]
    fn conflict_probe_deterministic() {
        let primary = stable_ip(MESH, A);
        let taken: HashSet<_> = [primary, stable_ip(MESH, B)].into_iter().collect();
        let probed = assign_ip(MESH, A, &taken).unwrap();
        assert_ne!(probed, primary);
        assert_eq!(probed, assign_ip(MESH, A, &taken).unwrap());
        let o = probed.octets();
        assert!((SLOT_MIN..=SLOT_MAX).contains(&o[3]));
        // 释放主槽位后回到主槽位（探测与 taken 一致）
        let empty: HashSet<Ipv4Addr> = HashSet::new();
        assert_eq!(assign_ip(MESH, A, &empty).unwrap(), primary);
    }

    /// 槽位耗尽：253 槽位全占 → TUN-001
    #[test]
    fn slots_exhausted_reports_error() {
        let taken: HashSet<_> = (SLOT_MIN..=SLOT_MAX)
            .map(|o| Ipv4Addr::new(10, 66, 0, o))
            .collect();
        assert_eq!(taken.len(), 253);
        let err = assign_ip(MESH, A, &taken).unwrap_err();
        assert!(err.to_string().starts_with("TUN-001"), "{err}");
    }

    /// 接口名 15 字符合规：前缀 + mesh 前 10；短 mesh 原样
    #[test]
    fn iface_name_within_ifnamisz() {
        let long = "0123456789abcdef-mesh";
        let name = iface_name(long);
        assert_eq!(name, "ftun-0123456789");
        assert_eq!(name.len(), IFNAME_MAX_LEN);
        assert_eq!(iface_name("m1"), "ftun-m1");
    }

    /// 重复成员 → TUN-002
    #[test]
    fn duplicate_member_rejected() {
        let err = build_mapping(MESH, &[A, A]).unwrap_err();
        assert!(err.to_string().starts_with("TUN-002"), "{err}");
    }
}
