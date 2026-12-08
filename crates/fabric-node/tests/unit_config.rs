//! FileConfig / NodeConfig 公开面单元测试（外部视角，仅 pub API）
//!
//! 覆盖缺口：非法 TOML 错误路径、PFA 4.2 / PF 4.5 默认值契约、端口 0 关闭传输语义（FR-CONN-08）、
//! [[tunnel]] / [[peer]] 节解析与缺省字段、dht 透传、缺省路径派生、读取错误上报。
//! TOML 一律内存字符串构造后写入临时目录加载，不触碰真实 ~/.fabric。

use std::path::PathBuf;

use fabric_node::{FileConfig, NodeConfig, PeerSection};

/// 唯一临时目录（按进程 + tag 隔离，测试结束清理）
fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fabric-cfg-unit-{}-{tag}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// 内存 TOML 字符串 → 临时文件 → FileConfig::load
fn load_str(tag: &str, raw: &str) -> Result<FileConfig, String> {
    let p = temp_dir(tag).join("fabric.toml");
    std::fs::write(&p, raw).unwrap();
    FileConfig::load(&p)
}

/// 非法 TOML 必须显式报错且指明来源（错误路径此前无任何测试）
#[test]
fn invalid_toml_reports_parse_error() {
    let err = load_str("bad", "quic_port = ").unwrap_err();
    assert!(
        err.contains("fabric.toml 解析失败"),
        "错误须指明 fabric.toml 解析失败: {err}"
    );
}

/// 空 fabric.toml = 全默认（PFA 4.2 缺省节结构 / PF 4.5 参数总表契约）
#[test]
fn empty_toml_yields_pfa_defaults() {
    let cfg = load_str("empty", "").unwrap();
    let nc = cfg.to_node_config();
    assert_eq!(nc.quic_port, 4001);
    assert_eq!(nc.tcp_port, 4001);
    assert!(nc.mdns, "L1 mDNS 缺省开（2026-12-08 裁决：降级链入口）");
    assert!(nc.dht, "L3 DHT 缺省开（公共 DHT 发布/查询）");
    // 未配置 bootstrap / relay → 内置公共列表兜底（含 /p2p 段可拨号）
    assert!(
        nc.dht_bootstrap_or_default().iter().all(|a| a.contains("/p2p/")),
        "内置 bootstrap 缺省非空且含 /p2p 段"
    );
    assert!(
        nc.relay_addrs_or_default().iter().all(|a| a.contains("/p2p/")),
        "内置 relay 缺省非空且含 /p2p 段"
    );
    assert_eq!(nc.dht_publish_interval_secs, 1800);
    assert_eq!(nc.dht_record_ttl_secs, 7200);
    assert!(!nc.relay_role, "服务角色缺省关闭");
    assert_eq!(nc.rendezvous_namespace, "fabric");
    assert_eq!(nc.idle_timeout_secs, 300);
    assert_eq!(nc.retry_interval_secs, 30);
    assert_eq!(nc.pending_timeout_secs, 60);
    assert!(nc.key_file.is_none(), "缺 [identity] 时首启生成密钥（PFA 4.2）");
    assert!(nc.allowed_peers.is_empty(), "名单缺省为空 = 仅按配额");
}

/// FR-CONN-08：端口 0 = 关闭对应传输，to_node_config 不得改写
#[test]
fn zero_port_disables_transport() {
    let cfg = load_str("zero", "[listen]\nquic_port = 0\ntcp_port = 0\n").unwrap();
    let nc = cfg.to_node_config();
    assert_eq!(nc.quic_port, 0);
    assert_eq!(nc.tcp_port, 0);
}

/// [[tunnel]] 节：多条解析 + proto 缺省 echo（M1 联调形态）+ addr 可缺省走发现
#[test]
fn tunnel_section_parses_with_echo_default() {
    let raw = r#"
[[tunnel]]
local_port = 7001
via = "12D3KooWVia"
target = "nas:8080"

[[tunnel]]
local_port = 7002
via = "12D3KooWVia2"
proto = "tcp"
target = "10.0.0.9:22"
addr = "/ip4/10.0.0.9/tcp/4001/p2p/12D3KooWVia2"
"#;
    let cfg = load_str("tunnel", raw).unwrap();
    assert_eq!(cfg.tunnel.len(), 2);
    assert_eq!(cfg.tunnel[0].proto, "echo", "缺省 proto = echo");
    assert_eq!(cfg.tunnel[0].addr, "", "addr 可缺省（走发现）");
    assert_eq!(cfg.tunnel[1].proto, "tcp");
    assert!(!cfg.tunnel[1].addr.is_empty());
}

/// [[peer]] 缺字段按 serde(default) 补空串而非解析失败；peer 表透传进 NodeConfig.peers
#[test]
fn peer_section_defaults_missing_fields() {
    let raw = "[[peer]]\nid = \"a1b2c3d4e5f60708\"\n";
    let cfg = load_str("peer-def", raw).unwrap();
    assert_eq!(cfg.peer.len(), 1);
    assert_eq!(cfg.peer[0].addr, "");
    assert_eq!(cfg.peer[0].token, "");
    assert_eq!(cfg.peer[0].name, "");
    assert_eq!(cfg.to_node_config().peers.len(), 1, "peer 表须透传到连接域");
}

/// [discovery] dht 标志透传（L3 默认关闭，显式开启生效）
#[test]
fn dht_flag_maps_to_node_config() {
    let cfg = load_str("dht", "[discovery]\ndht = true\n").unwrap();
    assert!(cfg.to_node_config().dht);
}

/// mDNS 显式开关（2026-12-08 裁决：缺省开，显式 mdns = false 关闭生效）
#[test]
fn mdns_flag_defaults_on_and_explicit_off() {
    let on = load_str("mdns-on", "[discovery]\n").unwrap();
    assert!(on.to_node_config().mdns, "缺省（未配置 mdns）= 开");
    let off = load_str("mdns-off", "[discovery]\nmdns = false\n").unwrap();
    assert!(!off.to_node_config().mdns, "显式 mdns = false 关闭生效");
}

/// [discovery] 扩展字段透传：bootstrap / relay 列表、发布周期与 TTL（0 = 内置默认）
#[test]
fn discovery_extended_fields_map_to_node_config() {
    let raw = "[discovery]\ndht_bootstrap = [\"/ip4/1.2.3.4/tcp/4001/p2p/12D3KooWBoot\"]\nrelay_addrs = [\"/ip4/5.6.7.8/tcp/4001/p2p/12D3KooWRelay\"]\ndht_publish_interval_secs = 900\ndht_record_ttl_secs = 3600\n";
    let nc = load_str("disc-ext", raw).unwrap().to_node_config();
    assert_eq!(nc.dht_bootstrap, vec!["/ip4/1.2.3.4/tcp/4001/p2p/12D3KooWBoot"]);
    assert_eq!(nc.relay_addrs, vec!["/ip4/5.6.7.8/tcp/4001/p2p/12D3KooWRelay"]);
    assert_eq!(nc.dht_publish_interval_secs, 900);
    assert_eq!(nc.dht_record_ttl_secs, 3600);
    // 空 bootstrap 列表 → 消费方回退内置公共列表
    let empty = load_str("disc-ext-empty", "[discovery]\ndht_bootstrap = []\n").unwrap().to_node_config();
    assert!(empty.dht_bootstrap.is_empty());
    assert!(empty.dht_bootstrap_or_default().first().unwrap().contains("/p2p/"));
}

/// 缺省路径派生契约：~/.fabric 布局 + 显式 tokens_file 优先
#[test]
fn default_paths_derive_from_fabric_dir() {
    assert!(
        NodeConfig::default_key_file().ends_with(".fabric/ed25519.key"),
        "缺省密钥路径 = ~/.fabric/ed25519.key"
    );
    assert!(NodeConfig::default_fabric_dir().ends_with(".fabric"));
    let mut nc = NodeConfig::default();
    nc.auth.tokens_file = Some(PathBuf::from("/tmp/x/tokens.toml"));
    assert_eq!(nc.tokens_file(), PathBuf::from("/tmp/x/tokens.toml"));
}

/// load 指向目录：exists() 为真但读取失败 → 显式 Err（不得静默回退默认配置）
#[test]
fn load_reports_read_error_for_directory() {
    let dir = temp_dir("dir-load");
    let err = FileConfig::load(&dir).unwrap_err();
    assert!(err.contains("读取"), "读取错误须上报: {err}");
}

/// PeerSection Default 构造可用（CLI peer add 空表起点）
#[test]
fn peer_section_default_is_blank() {
    let p = PeerSection::default();
    assert!(p.id.is_empty() && p.addr.is_empty() && p.token.is_empty() && p.name.is_empty());
}

/// [ssh] 段（PF v1.5 6.14 / FD-13）：缺省 port=22（本机 sshd），可显式覆盖；
/// target=ssh 保留字授权时的真实出站目标来源。
#[test]
fn ssh_section_defaults_to_22_and_maps_to_node_config() {
    let cfg = load_str("ssh-default", "").unwrap();
    assert_eq!(cfg.to_node_config().ssh_port, 22, "缺省 [ssh] port = 22（本机 sshd）");
    let cfg2 = load_str("ssh-custom", "[ssh]\nport = 2222\n").unwrap();
    assert_eq!(cfg2.to_node_config().ssh_port, 2222, "[ssh] port 应可覆盖");
}

/// [[print]] 节（PF v1.5 6.15）：缺省 backend=cups / rpm=0，显式值透传；
/// 多条 [[print]] = 多个显式注册的打印网关；缺省（未配置）= 空 vec（serve 不装配，6.15 显式注册）
#[test]
fn print_section_defaults_and_passthrough() {
    let cfg = load_str("print-default", "").unwrap();
    assert!(cfg.print.is_empty(), "缺省无 [[print]] = 不装配打印网关");
    let cfg2 = load_str(
        "print-custom",
        "[[print]]\nbackend = \"cups\"\nrpm = 120\n[[print]]\n",
    )
    .unwrap();
    assert_eq!(cfg2.print.len(), 2, "两条 [[print]] 须各自成节");
    assert_eq!(cfg2.print[0].backend, "cups");
    assert_eq!(cfg2.print[0].rpm, 120, "rpm 显式透传");
    assert_eq!(cfg2.print[1].backend, "cups", "backend 缺省 cups");
    assert_eq!(cfg2.print[1].rpm, 0, "rpm 缺省 0 = 不限速");
    let d = fabric_node::PrintSection::default();
    assert_eq!(d.backend, "cups");
    assert_eq!(d.rpm, 0);
}
