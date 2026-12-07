//! fabric facade 外部视角核验（FD-9：三类消费者只依赖本 crate）。
//! 覆盖：BlockStream 公开面（FR-CONV-07 / PF 6.7，经 facade 重导出可用）、
//! peers 查询视图 serde 形状（PF v1.3 4.6.6）、allow Gate（FR-GATE-06/02）、
//! TunIp 映射（FR-CONV-10）、身份与短 id（PF 4.6.1）、类型面编译期可达性。
//! FR-BIND-06 红线：本文件只 use fabric::…，不触及 fabric-node / fabric-convert 内部。

use std::sync::Arc;

use fabric::{
    encode_ack, encode_block, identity_init, iface_name, normalize_path, short_id_of, stable_ip,
    AllowEntry, AllowFileGate, Begin, FabricError, FabricTunError, FrameKind, GrantBrief,
    InMemoryResumeStore, PeerView, ResumeKey, ResumeStore, SessionView, ACK_WINDOW, BLOCK_SIZE,
    MAX_TOTAL_LEN, RETRANSMIT_DEFAULT,
};

/// BlockStream 公开面经 facade 可达：常量契约、续传键与路径规范化、内存续传存储、
/// BEGIN 信封 roundtrip、块/ACK 帧编码形状
#[test]
fn blockstream_surface_via_facade() {
    // 常量契约（PF 6.7 权威值固化）
    assert_eq!(BLOCK_SIZE, 256 * 1024, "单块 256 KiB");
    assert_eq!(ACK_WINDOW, 4, "ACK 窗口");
    assert_eq!(RETRANSMIT_DEFAULT, std::time::Duration::from_secs(1), "缺省重传间隔");
    assert_eq!(MAX_TOTAL_LEN, 1024u64 * 1024 * 1024 * 1024, "单文件总量上限 1 TiB");
    // 续传键：job-id 非空 + 路径规范化（空段折叠 + '.' 折叠）；空 job-id / '..' 穿越必须 FS-001 拒绝
    let key = ResumeKey::new("job-1", "/tmp//./b.bin").unwrap();
    assert_eq!(key.job_id, "job-1");
    assert_eq!(key.path, "tmp/b.bin", "应折叠为规范化相对路径");
    assert!(matches!(ResumeKey::new("", "a.bin"), Err(FabricError::Fs(_))), "空 job-id 须拒绝");
    assert!(matches!(ResumeKey::new("j", "../escape"), Err(FabricError::Fs(_))), "'..' 穿越须拒绝");
    assert_eq!(normalize_path("/x//./y.txt").unwrap(), "x/y.txt");
    // 内存续传存储（ResumeStore trait 经 facade 可用）：高水位推进 / 读取 / 清除
    let store = Arc::new(InMemoryResumeStore::default());
    let miss = ResumeKey::new("j2", "a.bin").unwrap();
    assert_eq!(store.watermark(&miss), None, "无记录应为 None");
    store.set_watermark(&miss, 7);
    assert_eq!(store.watermark(&miss), Some(7), "高水位应可推进并读取");
    store.clear(&miss);
    assert_eq!(store.watermark(&miss), None, "传输完成后应清除");
    // BEGIN 信封：encode（META 帧承载）→ parse roundtrip，字段原样还原
    let begin = Begin::new(&key, 12345);
    let frame = begin.encode().unwrap();
    assert_eq!(frame.kind, FrameKind::Meta, "BEGIN 由 META 帧承载");
    let decoded = Begin::parse(&frame.payload).unwrap();
    assert_eq!(decoded.op, "fs-begin", "BEGIN 报文标识");
    assert_eq!(decoded.job_id, key.job_id);
    assert_eq!(decoded.path, key.path);
    assert_eq!(decoded.total_len, 12345);
    // 块帧形状：DATA 帧载荷 [0x01][seq u32 LE][sha256 32B][data]（应用数据原样保留在尾段）
    let block = encode_block(7, &[0u8; 32], b"payload").unwrap();
    assert_eq!(block.kind, FrameKind::Data);
    assert_eq!(&block.payload[37..], b"payload");
    // ACK 帧形状：载荷 = watermark u32 LE
    let ack = encode_ack(9).unwrap();
    assert_eq!(ack.kind, FrameKind::Ack);
    assert_eq!(ack.payload.as_ref(), 9u32.to_le_bytes());
}

/// peers 查询视图经 facade 可达（PF v1.3 4.6.6）：PeerView/SessionView serde roundtrip
/// ——cli 反序列化 serve 写出的 runtime.json 复用该形状，字段漂移即断言失败
#[test]
fn peer_view_serde_roundtrip_via_facade() {
    let view = PeerView {
        short_id: "0123456789abcdef".to_string(),
        peer_id: "12D3KooWPeerAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_string(),
        direction: "out".to_string(),
        via_relay: true,
        sessions: vec![SessionView {
            proto: "/peercap/httpapi/1.0.0".to_string(),
            direction: "in".to_string(),
            via_relay: false,
            bytes_tx: 11,
            bytes_rx: 22,
        }],
        grant: Some("fixed-token".to_string()),
        usage: None,
        capabilities: vec!["/peercap/cast/1.0.0".to_string()],
        grants: vec![GrantBrief {
            proto: "cast".to_string(),
            target: "*".to_string(),
            usage_ttl: Some(7200),
            usage_start: Some(1_732_771_200),
            share_ttl: Some(86_400),
            share_expires_at: Some(1_732_857_600),
        }],
        alias: None,
    };
    let back: PeerView = serde_json::from_str(&serde_json::to_string(&view).unwrap()).unwrap();
    assert_eq!(back.short_id, "0123456789abcdef");
    assert_eq!(back.direction, "out");
    assert!(back.via_relay);
    assert_eq!(back.sessions[0].proto, "/peercap/httpapi/1.0.0");
    assert_eq!(back.sessions[0].bytes_tx, 11);
    assert_eq!(back.sessions[0].bytes_rx, 22);
    assert_eq!(back.grant.as_deref(), Some("fixed-token"), "授权来源应原样还原");
    assert!(back.usage.is_none(), "无记账事实时 usage 字段省略（FR-STAT-04）");
    assert_eq!(
        back.capabilities,
        vec!["/peercap/cast/1.0.0"],
        "对端能力集应原样还原（PF v1.7 AUTH 握手交换）"
    );
    assert_eq!(
        back.grants[0],
        GrantBrief {
            proto: "cast".to_string(),
            target: "*".to_string(),
            usage_ttl: Some(7200),
            usage_start: Some(1_732_771_200),
            share_ttl: Some(86_400),
            share_expires_at: Some(1_732_857_600),
        },
        "对端授权简报应原样还原（PF v2.0.1 AUTH 握手 grant_brief 交换）"
    );
}

/// allow Gate 公开面经 facade 可达：peer × proto × 资源模式三维匹配、
/// '*' 目标通配、空 Gate = 默认拒绝（FR-GATE-02）
#[test]
fn allow_gate_surface_via_facade() {
    let gate = AllowFileGate::from_entries(vec![
        AllowEntry::new("peerA", "/peercap/httpapi/1.0.0").with_target("/api/*"),
        AllowEntry::new("peerB", "/peercap/mqtt/1.0.0").with_target("*"),
    ]);
    assert!(
        gate.matches("peerA", "/peercap/httpapi/1.0.0", "/api/users"),
        "三维全中应放行"
    );
    assert!(
        !gate.matches("peerA", "/peercap/httpapi/1.0.0", "/other/x"),
        "白名单外路径应拒绝"
    );
    assert!(!gate.matches("peerC", "/peercap/httpapi/1.0.0", "/api/users"), "未登记 peer 应拒绝");
    assert!(
        gate.matches("peerB", "/peercap/mqtt/1.0.0", "home/+/state"),
        "'*' 目标应全放行"
    );
    assert!(
        !AllowFileGate::from_entries(vec![]).matches("peerA", "/peercap/httpapi/1.0.0", "/api/*"),
        "空白名单 = 一切共享被拒（FR-GATE-02 默认拒绝）"
    );
}

/// TunIp 映射经 facade 可达（FR-CONV-10）：稳定 IP / 接口名 / 建表最小行为 + 常量 + 错误枚举
#[test]
fn tun_surface_via_facade() {
    assert_eq!(fabric::MESH_CIDR, "10.66.0.0/24");
    assert_eq!(fabric::TUN_MTU, 1280);
    let ip = stable_ip("facade-mesh", "12D3KooWPeerAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA");
    assert_eq!(&ip.octets()[..3], &[10, 66, 0], "稳定 IP 应落在 mesh 网段");
    assert!(
        (fabric::SLOT_MIN..=fabric::SLOT_MAX).contains(&ip.octets()[3]),
        "槽位应落在可用主机位"
    );
    assert!(iface_name("facade-mesh").starts_with("ftun-"), "接口名前缀契约");
    let err = fabric::build_mapping("facade-mesh", &["p", "p"]).unwrap_err();
    assert!(
        matches!(err, FabricTunError::MemberDuplicated(_)),
        "TUN-002 错误枚举经 facade 可达：{err}"
    );
}

/// 身份与短 id 经 facade 可达（PF 4.6.1）：identity_init 生成 + 幂等复用，
/// short_id_of 确定性 16 hex，非法 PeerId 返回 None
#[test]
fn identity_and_short_id_via_facade() {
    let dir = std::env::temp_dir().join(format!("fabric-facade-id-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let key = dir.join("ed25519.key");
    let peer_id = identity_init(&key).unwrap();
    assert!(peer_id.starts_with("12D3KooW"), "Ed25519 PeerId 前缀：{peer_id}");
    assert_eq!(identity_init(&key).unwrap(), peer_id, "已存在密钥应复用同一身份");
    let short = short_id_of(&peer_id).expect("合法 PeerId 必有短 id");
    assert_eq!(short.len(), 16, "短 id 恒 16 字符");
    assert!(short.chars().all(|c| c.is_ascii_hexdigit()), "短 id 应为 hex：{short}");
    assert_eq!(short_id_of("not-a-peer-id"), None, "非法 PeerId 应返回 None");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 类型面编译期可达性核验（FR-BIND-06）：上层引用的全部公开类型仅经 facade 即可命名；
/// FR-GATE 常量与基座版本同源可达。仅签名引用不构造实例（#[allow(dead_code)] 防误报）
#[test]
fn type_surface_reachable_via_facade() {
    #[allow(dead_code, clippy::too_many_arguments)] // 类型面签名引用，非运行时函数
    fn take(
        _cfg: fabric::NodeConfig,
        _file: fabric::FileConfig,
        _peer: fabric::PeerSection,
        _view: fabric::PeerView,
        _session: fabric::SessionView,
        _event: fabric::NodeEvent,
        _state: fabric::ConnState,
        _store: fabric::TokenStore,
        _registry: fabric::Registry,
        _begin: fabric::Begin,
        _bcfg: fabric::BlockStreamConfig,
        _resume: fabric::InMemoryResumeStore,
        _deny: fabric::DefaultDenyGate,
        _ferr: fabric::FabricError,
        _terr: fabric::FabricTunError,
        _frame: fabric::Frame,
        _http: fabric::HttpGwConfig,
        _mqtt: fabric::MqttGwConfig,
        _tcp: fabric::TcpForwardConfig,
        _udp: fabric::UdpSessionConfig,
        _uds: fabric::UdsForwardConfig,
        _serial: fabric::SerialTapConfig,
    ) {
    }
    // Gate trait 约束与 FabricRuntimeGate 别名（绑定包 bridge 层直接引用形态）
    fn gate_bound<G: fabric::Gate>(_g: G) {}
    gate_bound(fabric::DefaultDenyGate);
    let _runtime_gate: &fabric::FabricRuntimeGate = &fabric::DefaultDenyGate;
    assert_eq!(fabric::FLAG_EOM, 0x01, "帧标志 EOM");
    assert_eq!(fabric::FLAG_URGENT, 0x02, "帧标志 URGENT");
    assert_eq!(fabric::GATE_RECHECK, std::time::Duration::from_secs(30), "Gate 周期复核默认间隔");
    assert!(!fabric::VERSION.is_empty(), "基座版本经 facade 可达");
}
