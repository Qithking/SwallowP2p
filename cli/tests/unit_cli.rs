//! cli 纯函数 / 命令树外部视角回归（lib 拆分后 tests/ 可达，src/main.rs 内部项不再受限）。
//! 覆盖三类缺口（原 bin-only 时 tests/ 无法触及）：
//! ① gw_gate 配置缺失 / 非法 TOML 时回退 DefaultDenyGate；
//! ② 命令树 clap 解析关键组合的 args 精确映射；
//! ③ parse_ttl 溢出输入显式报错。

use std::path::PathBuf;

use clap::Parser;
use fabric::{Gate, GateDecision, PeerId, StreamRequest};

use fabric_cli::{gw_gate, parse_ttl, Cli, Cmd, GwOp, RelayOp, TokenOp, TunnelOp};

/// DefaultDenyGate 与 AllowFileGate 的 Deny reason 文本可区分（fabric-convert gate.rs 口径）：
/// 前者恒以 "default-deny" 开头——以此确证回退目标确为 DefaultDenyGate 而非空 AllowFileGate
fn deny_reason_of(gate: &dyn Gate) -> String {
    let req = StreamRequest::subflow(PeerId::new("12D3KooWTest"), "/peercap/httpapi/1.0.0");
    match gate.admit(&req) {
        GateDecision::Deny { reason } => reason,
        other => panic!("预期 Deny 决策，实际：{other:?}"),
    }
}

/// ① 配置文件不存在：FileConfig::load 返回 Ok(default)（无 gate.allow_file）→ 回退 DefaultDenyGate
#[test]
fn gw_gate_missing_config_falls_back_to_default_deny_gate() {
    let config = std::env::temp_dir().join(format!("fabric-cli-unit-missing-{}.toml", std::process::id()));
    let _ = std::fs::remove_file(&config); // 确保不存在
    let gate = gw_gate(&[], "/peercap/httpapi/1.0.0", &config).unwrap();
    let reason = deny_reason_of(gate.as_ref());
    assert!(reason.starts_with("default-deny"), "应回退 DefaultDenyGate，实际 reason：{reason}");
}

/// ① 非法 TOML：FileConfig::load 返回 Err → 显式警告后回退 DefaultDenyGate
#[test]
fn gw_gate_invalid_toml_falls_back_to_default_deny_gate() {
    let config = std::env::temp_dir().join(format!("fabric-cli-unit-invalid-{}.toml", std::process::id()));
    std::fs::write(&config, "[gate").unwrap(); // 未闭合表头，非法 TOML
    let gate = gw_gate(&[], "/peercap/httpapi/1.0.0", &config).unwrap();
    let reason = deny_reason_of(gate.as_ref());
    let _ = std::fs::remove_file(&config);
    assert!(reason.starts_with("default-deny"), "应回退 DefaultDenyGate，实际 reason：{reason}");
}

/// ② relay run --config / relay 顶层旧口径 fallback / serve --config 的 args 精确映射
#[test]
fn relay_and_serve_parse_config_paths() {
    let cli = Cli::try_parse_from(["fabric", "relay", "run", "--config", "r.toml"]).unwrap();
    match cli.cmd {
        Cmd::Relay { config, op } => {
            // --config 由子命令消费，顶层保持默认值兜底（与 lib 内单测口径一致）
            assert_eq!(config, PathBuf::from("relay.toml"));
            match op {
                Some(RelayOp::Run { config }) => assert_eq!(config, PathBuf::from("r.toml")),
                None => panic!("relay run 子命令应解析为 Some(RelayOp::Run)"),
            }
        }
        _ => panic!("应为 Relay 命令"),
    }
    let cli = Cli::try_parse_from(["fabric", "relay", "--config", "r2.toml"]).unwrap();
    match cli.cmd {
        Cmd::Relay { config, op } => {
            assert!(op.is_none(), "无子命令时 op 应为 None（旧口径 fallback）");
            assert_eq!(config, PathBuf::from("r2.toml"));
        }
        _ => panic!("应为 Relay 命令"),
    }
    let cli = Cli::try_parse_from(["fabric", "serve", "--config", "f.toml"]).unwrap();
    match cli.cmd {
        Cmd::Serve { config } => assert_eq!(config, PathBuf::from("f.toml")),
        _ => panic!("应为 Serve 命令"),
    }
}

/// ② tunnel open：--via 与旧用法别名 --addr 均映射到 via 字段（兼容承诺），缺省项取默认值
#[test]
fn tunnel_open_via_and_addr_alias_map_to_via_field() {
    let via = "/ip4/10.0.0.1/tcp/4001/p2p/12D3KooWTEST";
    for arg in ["--via", "--addr"] {
        let cli = Cli::try_parse_from(["fabric", "tunnel", "open", "8080", arg, via]).unwrap();
        match cli.cmd {
            Cmd::Tunnel {
                op: TunnelOp::Open { local_port, via: parsed, proto, target, timeout, .. },
            } => {
                assert_eq!(local_port, 8080);
                assert_eq!(parsed, via, "{arg} 应精确映射到 via 字段");
                assert_eq!(proto, "echo"); // 缺省 echo（联调）
                assert_eq!(target, ""); // 缺省空 target
                assert_eq!(timeout, 20); // 缺省 20s
            }
            _ => panic!("应为 Tunnel open 命令"),
        }
    }
}

/// ② token 各子命令（create / list / revoke）的 args 精确映射
#[test]
fn token_subcommands_map_fields_exactly() {
    let cli = Cli::try_parse_from([
        "fabric", "token", "create", "--name", "svc", "--fixed", "--ttl", "1h", "--config", "c.toml",
    ])
    .unwrap();
    match cli.cmd {
        Cmd::Token { op: TokenOp::Create { name, fixed, ttl, config } } => {
            assert_eq!(name, "svc");
            assert!(fixed);
            assert_eq!(ttl, "1h");
            assert_eq!(config, PathBuf::from("c.toml"));
        }
        _ => panic!("应为 Token create 命令"),
    }
    let cli = Cli::try_parse_from(["fabric", "token", "list"]).unwrap();
    match cli.cmd {
        Cmd::Token { op: TokenOp::List { config } } => assert_eq!(config, PathBuf::from("fabric.toml")), // 缺省路径
        _ => panic!("应为 Token list 命令"),
    }
    let cli = Cli::try_parse_from(["fabric", "token", "revoke", "tk-abcd"]).unwrap();
    match cli.cmd {
        Cmd::Token { op: TokenOp::Revoke { id, config } } => {
            assert_eq!(id, "tk-abcd");
            assert_eq!(config, PathBuf::from("fabric.toml"));
        }
        _ => panic!("应为 Token revoke 命令"),
    }
}

/// ② gw http / gw mqtt 的 args 精确映射（含可重复的 --allow/--sub/--for）
#[test]
fn gw_http_and_mqtt_map_fields_exactly() {
    let cli = Cli::try_parse_from([
        "fabric", "gw", "http", "--base", "http://127.0.0.1:8123",
        "--allow", "GET /api/*", "--for", "12D3KooWPEER", "--config", "g.toml",
    ])
    .unwrap();
    match cli.cmd {
        Cmd::Gw { op: GwOp::Http { base, allow, for_peers, config } } => {
            assert_eq!(base, "http://127.0.0.1:8123");
            assert_eq!(allow, vec!["GET /api/*"]);
            assert_eq!(for_peers, vec!["12D3KooWPEER"]);
            assert_eq!(config, PathBuf::from("g.toml"));
        }
        _ => panic!("应为 gw http 命令"),
    }
    let cli = Cli::try_parse_from([
        "fabric", "gw", "mqtt", "--broker", "127.0.0.1:1884", "--sub", "home/+/state",
    ])
    .unwrap();
    match cli.cmd {
        Cmd::Gw { op: GwOp::Mqtt { broker, sub, for_peers, config } } => {
            assert_eq!(broker, "127.0.0.1:1884");
            assert_eq!(sub, vec!["home/+/state"]);
            assert!(for_peers.is_empty()); // 缺省空 → 回退 config gate.allow_file
            assert_eq!(config, PathBuf::from("fabric.toml"));
        }
        _ => panic!("应为 gw mqtt 命令"),
    }
}

/// ③ parse_ttl 溢出输入（2^64 秒超出 u64）显式报错而非回绕
#[test]
fn parse_ttl_overflow_reports_error() {
    assert!(parse_ttl("18446744073709551616s").is_err());
}
