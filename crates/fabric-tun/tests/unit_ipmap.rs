//! fabric-tun 纯逻辑层外部视角单测（Rust 集成测试：只经 pub API，不动 src/）。
//! 聚焦 lib.rs 模块内测试未覆盖的契约：常量契约固化 / 主槽位优先 / 探测像集耗尽 /
//! 建表注入性与粘性追加 / 字典序冲突仲裁 / 错误枚举变体 / iface_name 边界。
//! 依据：FR-CONV-10 / PF 6.10。

use std::collections::HashSet;
use std::net::Ipv4Addr;

use fabric_tun::{
    assign_ip, build_mapping, iface_name, stable_ip, FabricTunError, IFACE_PREFIX, IFNAME_MAX_LEN,
    MESH_CIDR, PROBE_MAX, SALT_PREFIX, SLOT_MAX, SLOT_MIN, TUN_MTU,
};

const MESH: &str = "mesh01ab";
const A: &str = "12D3KooWPeerAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

/// 常量契约固化（文档权威值）：任一常量漂移即断言失败，防止静默改口径
#[test]
fn constants_match_documented_values() {
    assert_eq!(SALT_PREFIX, "peercap-tun:", "盐前缀 D-REQ-01⑤ 现状值");
    assert_eq!(MESH_CIDR, "10.66.0.0/24", "mesh 网段：仅此段进 TUN");
    assert_eq!(TUN_MTU, 1280, "TUN 接口 MTU（PF 6.10）");
    assert_eq!(IFACE_PREFIX, "ftun-", "接口名前缀（Linux/Windows）");
    assert_eq!(IFNAME_MAX_LEN, 15, "Linux IFNAMSIZ 15 字符（不含结尾 NUL）");
    assert_eq!((SLOT_MIN, SLOT_MAX), (2, 254), ".0 网络 / .1 网关 / .255 广播保留");
    assert_eq!(usize::from(SLOT_MAX - SLOT_MIN) + 1, 253, "可用主机槽位总数应为 253");
    assert_eq!(PROBE_MAX, 253, "double hashing 全覆盖探测步数（h2 与 253 互质 ⇒ k=0..252 双射覆盖全部槽位）");
    // MESH_CIDR 形状可按 "a.b.c.d/prefix" 解析且前缀为 24（上层路由配置依赖此形状）
    let (addr, prefix) = MESH_CIDR.split_once('/').expect("CIDR 应含 '/' 分段");
    let ip: Ipv4Addr = addr.parse().expect("网段地址应可解析");
    assert_eq!(prefix, "24", "前缀长度应为 24");
    assert_eq!(ip, Ipv4Addr::new(10, 66, 0, 0), "网段应为 10.66.0.0");
}

/// 稳定 IP：确定性 + 槽位边界；空串 / 多字节 / 超长等极端输入不 panic
#[test]
fn stable_ip_deterministic_and_within_slot_bounds() {
    let long = "x".repeat(4096);
    let inputs = ["", "mesh", MESH, "网格甲乙丙", long.as_str()];
    for mesh in inputs {
        for i in 0..64u32 {
            let peer = format!("peer-{i}");
            let ip = stable_ip(mesh, &peer);
            // 关键断言：结果恒为 10.66.0.<slot>，且 slot ∈ [SLOT_MIN, SLOT_MAX]
            let oct = ip.octets();
            assert_eq!(&oct[..3], &[10, 66, 0], "必须落在 mesh 网段：{ip}");
            assert!((SLOT_MIN..=SLOT_MAX).contains(&oct[3]), "槽位越界：{ip}");
            assert_eq!(stable_ip(mesh, &peer), ip, "同输入必须恒同输出（纯函数）");
        }
    }
}

/// 单成员分配：主槽位空闲即返回主槽位（与无关占用无关）；被占则探测让位且确定性
#[test]
fn assign_ip_prefers_primary_and_probes_deterministically() {
    let primary = stable_ip(MESH, A);
    // taken 不含主槽位（含若干无关占用）→ 仍返回主槽位
    let unrelated: HashSet<Ipv4Addr> = [10u8, 20, 30]
        .into_iter()
        .map(|o| Ipv4Addr::new(10, 66, 0, o))
        .filter(|ip| *ip != primary)
        .collect();
    assert_eq!(
        assign_ip(MESH, A, &unrelated).unwrap(),
        primary,
        "主槽位空闲必须优先返回主槽位"
    );
    // 主槽位被占 → 让位到探测槽位；同 taken 恒同结果；探测槽位仍在网段内
    let taken: HashSet<Ipv4Addr> = unrelated.union(&[primary].into()).copied().collect();
    let probed = assign_ip(MESH, A, &taken).unwrap();
    assert_ne!(probed, primary, "主槽位被占不得返回主槽位");
    assert_eq!(
        assign_ip(MESH, A, &taken).unwrap(),
        probed,
        "同 (mesh, peer, taken) 必须恒同结果"
    );
    assert!(
        (SLOT_MIN..=SLOT_MAX).contains(&probed.octets()[3]),
        "探测槽位越界：{probed}"
    );
    // 空串 / 多字节 peer_id 不 panic 且结果落在网段内
    for pid in ["", "对端甲"] {
        let ip = assign_ip(MESH, pid, &HashSet::new()).unwrap();
        assert!((SLOT_MIN..=SLOT_MAX).contains(&ip.octets()[3]), "越界槽位：{ip}");
    }
}

/// 探测像集耗尽（TUN-001 强形态）：反复分配-占用候选序列，穷尽后按枚举变体确定性报错；
/// probe=0 首个候选必为主槽位；全部候选均落在网段内且不重复
#[test]
fn assign_ip_probe_image_exhaustion_reports_slots_exhausted() {
    let mut taken: HashSet<Ipv4Addr> = HashSet::new();
    let mut image: Vec<Ipv4Addr> = Vec::new();
    let mut exhausted: Option<FabricTunError> = None;
    // 安全上界 1024 > PROBE_MAX：若实现退化（重复分配同一槽位）测试会显式失败而非挂死
    for _ in 0..1024 {
        match assign_ip(MESH, A, &taken) {
            Ok(ip) => {
                assert!(taken.insert(ip), "重复分配同一槽位：{ip}");
                image.push(ip);
            }
            Err(e) => {
                exhausted = Some(e);
                break;
            }
        }
    }
    let err = exhausted.expect("候选穷尽后必须报错而非挂死");
    // 关键断言：按枚举变体匹配（外部视角不依赖字符串前缀），且错误携带 mesh_id
    assert!(
        matches!(err, FabricTunError::SlotsExhausted(ref m) if m.as_str() == MESH),
        "应为 TUN-001 SlotsExhausted：{err}"
    );
    assert_eq!(
        image.first(),
        Some(&stable_ip(MESH, A)),
        "主槽位必须是 probe=0 首个候选"
    );
    assert!(
        image.len() <= PROBE_MAX as usize,
        "候选数不得超过探测计数器上限 PROBE_MAX"
    );
    for ip in &image {
        assert!(
            (SLOT_MIN..=SLOT_MAX).contains(&ip.octets()[3]),
            "候选槽位越界：{ip}"
        );
    }
}

/// 空名单建表：空 map（上层空 mesh 的合法形态）
#[test]
fn build_mapping_empty_roster_yields_empty_map() {
    assert!(build_mapping(MESH, &[]).unwrap().is_empty());
}

/// 建表性质：映射互异（一成员一槽位）且全部落槽位界；
/// 粘性权威——追加字典序更大的新成员不得重算既有成员 IP（PF 6.10）
#[test]
fn build_mapping_injective_in_range_and_sticky_on_append() {
    let roster: Vec<String> = (0..8).map(|i| format!("sticky-{i:02}")).collect();
    let refs: Vec<&str> = roster.iter().map(String::as_str).collect();
    let base = build_mapping(MESH, &refs).unwrap();
    assert_eq!(base.len(), refs.len(), "每个成员都应分到槽位");
    let ips: HashSet<Ipv4Addr> = base.values().copied().collect();
    assert_eq!(ips.len(), base.len(), "成员映射必须互异");
    for ip in &ips {
        assert!((SLOT_MIN..=SLOT_MAX).contains(&ip.octets()[3]), "越界槽位：{ip}");
    }
    // 追加新成员（字典序在所有既有成员之后）：既有成员 IP 原样保留
    let mut extended = refs.clone();
    extended.push("zzz-late-join");
    let after = build_mapping(MESH, &extended).unwrap();
    for (pid, ip) in &base {
        assert_eq!(
            after.get(pid),
            Some(ip),
            "新成员加入不得重算既有成员 {pid}"
        );
    }
    assert_eq!(after.len(), refs.len() + 1, "新成员应获得槽位");
}

/// 主槽位冲突仲裁（字典序）：同主槽位两成员建表，字典序小者固定主槽位、大者探测让位；
/// 结果与传入顺序无关（集合级口径）
#[test]
fn build_mapping_resolves_primary_conflict_by_lexicographic_order() {
    let target = stable_ip(MESH, A);
    // blake3 确定性 → 在固定候选域中搜索与 A 主槽位相同的另一成员，结果恒定
    let b = (0..4096u32)
        .map(|i| format!("coll-{i}"))
        .find(|pid| stable_ip(MESH, pid) == target)
        .expect("253 槽位哈希域在 4096 候选内必可找到冲突");
    let map_fwd = build_mapping(MESH, &[A, b.as_str()]).unwrap();
    let map_rev = build_mapping(MESH, &[b.as_str(), A]).unwrap();
    assert_eq!(map_fwd, map_rev, "字典序仲裁保证建表与传入顺序无关");
    // 先占者固定主槽位；后占者让位到其增量探测结果（taken = 主槽位）
    assert_eq!(map_fwd.get(A), Some(&target), "字典序小者应固定主槽位");
    let b_taken: HashSet<Ipv4Addr> = [target].into_iter().collect();
    assert_eq!(
        map_fwd.get(b.as_str()),
        Some(&assign_ip(MESH, &b, &b_taken).unwrap()),
        "后占者应与其单成员增量探测一致"
    );
}

/// 重复成员（TUN-002）：按枚举变体匹配，错误信息携带重复的 PeerId
#[test]
fn build_mapping_duplicate_reports_member_duplicated() {
    let err = build_mapping(MESH, &[A, A]).unwrap_err();
    assert!(
        matches!(err, FabricTunError::MemberDuplicated(ref id) if id.as_str() == A),
        "应为 TUN-002 MemberDuplicated：{err}"
    );
}

/// 接口名边界：恰 10 字符全保留；11 字符截断至前 10；空 mesh_id 仅前缀；上限恰 15 字节
#[test]
fn iface_name_ascii_boundaries() {
    let take10 = "0123456789";
    assert_eq!(iface_name(take10), format!("{IFACE_PREFIX}{take10}"), "恰 10 字符应全保留");
    assert_eq!(iface_name("0123456789x"), "ftun-0123456789", "超长应截断至前 10 字符");
    assert_eq!(iface_name(""), IFACE_PREFIX, "空 mesh_id 仅保留前缀");
    assert_eq!(iface_name(take10).len(), IFNAME_MAX_LEN, "上限场景应恰 15 字节（IFNAMSIZ）");
}

/// 【待确认缺陷 TUN-DEF-01 证据】iface_name 按 char 数截断（10 char），而 Linux IFNAMSIZ
/// TUN-DEF-01 修复回归：接口名上限按 IFNAMSIZ 的 15 *字节* 核算——多字节 mesh_id
/// 按 UTF-8 边界安全截断，恒 ≤ 15 字节，设备面创建接口不再被内核拒绝。
#[test]
fn iface_name_multibyte_bytes_bound() {
    let name = iface_name("一二三四五六七八九十"); // 10 个汉字 = 30 字节
    assert!(
        name.len() <= IFNAME_MAX_LEN,
        "接口名 {name} 共 {} 字节，超 IFNAMSIZ 上限 {IFNAME_MAX_LEN}",
        name.len()
    );
    // 10 字节上限下恰好在 3 个汉字后截断（3×3=9 ≤ 10，第 4 个 3×4=12 > 10），不切半个字符
    assert_eq!(iface_name("一二三四五六七"), format!("{IFACE_PREFIX}一二三"));
}
