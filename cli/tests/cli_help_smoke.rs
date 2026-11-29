//! fabric-cli 命令树冒烟（外部视角：经编译产物二进制驱动）。
//! 可达性说明：cli 是 bin crate，命令解析 / 纯函数（parse_ttl、gw_gate 回退、
//! tunnel_open 参数校验等）均在 src/main.rs 内部（私有），tests/ 无法触及——
//! 该缺口已登记「bin crate 测试可达性受限」。本文件仅核验进程级公开面：
//! 版本号同源、顶层命令树完整、各子命令 --help 分支可渲染（缺子命令 / 缺装配即失败）。

use std::process::Command;

/// PF v1.2 第 9 章命令树全部顶层子命令（漂移即失败）
const SUBCOMMANDS: [&str; 11] = [
    "id", "token", "peer", "discover", "allow", "tunnel", "gw", "relay", "serve", "status", "peers",
];

fn fabric_bin() -> &'static str {
    env!("CARGO_BIN_EXE_fabric")
}

/// 版本同源：--version 输出须含 facade 的 VERSION（两者同取 workspace 版本，防漂移）
#[test]
fn version_output_matches_facade_version() {
    let out = Command::new(fabric_bin()).arg("--version").output().unwrap();
    assert!(out.status.success(), "--version 应成功退出");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains(fabric::VERSION),
        "--version 输出应含 facade 版本号 {}，实际：{stdout}",
        fabric::VERSION
    );
}

/// 顶层 --help 列出全部子命令（命令树完整性）
#[test]
fn top_level_help_lists_all_subcommands() {
    let out = Command::new(fabric_bin()).arg("--help").output().unwrap();
    assert!(out.status.success(), "--help 应成功退出");
    let stdout = String::from_utf8_lossy(&out.stdout);
    for name in SUBCOMMANDS {
        assert!(stdout.contains(name), "顶层 --help 缺少子命令 {name}");
    }
}

/// 每个顶层子命令的 --help 均成功渲染（各分支装配无缺参 panic / 未识别命令）
#[test]
fn every_subcommand_help_renders_successfully() {
    for name in SUBCOMMANDS {
        let out = Command::new(fabric_bin())
            .args([name, "--help"])
            .output()
            .unwrap_or_else(|e| panic!("子命令 {name} 进程启动失败：{e}"));
        assert!(
            out.status.success(),
            "子命令 {name} --help 应成功退出：{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
