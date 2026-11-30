//! group 命令族两进程联调（PF v1.4 第 9 章 / M5 批次②验收口径）。
//!
//! 场景：G = 真实 `fabric group create` 子进程（serve [group] 常驻形态，组口令签发/轮换经
//! stdout 一次性输出，组动作走本地 IPC）；B/C/D = 一次性 fabric 子进程（成员侧命令走
//! "临时节点短连接"）。
//! 流程：create → join×2 → grant×3（含双 TTL）→ pool 双口径可见（G=IPC / 成员=快照）
//! → remove C（条目整批回收）→ leave B（条目整批回收）→ rotate 断开全部成员
//! → 旧口令 join 失败（AUTH-001）→ 新口令 join 成功 → kill G。
//! 口径：HOME 四临时目录隔离（防 ~/.fabric 污染）+ 端口散列偏移（45000 段）。

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// G 启动 + 组口令输出轮询窗口（workspace 并行下子进程冷启动留裕量）
const READY_SECS: u64 = 60;
/// 成员 join 首次拨号重试窗口（G 监听就绪前的冷启动竞争）
const JOIN_ATTEMPTS: usize = 5;

fn temp_home(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fabric-group-cli-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("创建临时目录失败");
    dir
}

/// 成员端最小 fabric.toml（join/组命令内部强制客户端形态 quic/tcp=0，端口仅占位）
fn member_config(home: &Path) -> PathBuf {
    let key = home.join(".fabric").join("ed25519.key");
    let text = format!(
        "[identity]\nkey_file = \"{}\"\n\n[listen]\nquic_port = 0\ntcp_port = 0\n\n[discovery]\nmdns = false\n",
        key.display()
    );
    let path = home.join("fabric.toml");
    std::fs::write(&path, text).expect("成员配置写入失败");
    path
}

/// 一次性 fabric 子命令执行（HOME 隔离；stdout 全量收集）
fn run_cli(bin: &str, home: &Path, args: &[&str]) -> std::process::Output {
    Command::new(bin)
        .args(args)
        .env("HOME", home)
        .env("RUST_LOG", "warn")
        .output()
        .expect("fabric 子进程执行失败")
}

/// 断言子命令成功并返回 stdout 文本
fn assert_ok(out: &std::process::Output, what: &str) -> String {
    assert!(
        out.status.success(),
        "{what} 退出码非 0：{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// G 子进程（group create = serve [group] 常驻）：stdout 后台逐行收集供解析组 id/口令
fn spawn_g(bin: &str, config: &Path, home: &Path) -> (Child, Arc<Mutex<Vec<String>>>) {
    let mut child = Command::new(bin)
        .args(["group", "create", "--config", &config.to_string_lossy()])
        .env("HOME", home)
        .env("RUST_LOG", "warn")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("G 子进程拉起失败");
    let out = child.stdout.take().expect("G stdout 捕获失败");
    let lines: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            sink.lock().unwrap().push(line);
        }
    });
    (child, lines)
}

/// 轮询收集缓冲直到谓词满足（超时 panic 带现场输出）
fn wait_for(lines: &Arc<Mutex<Vec<String>>>, pred: impl Fn(&[String]) -> bool, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(READY_SECS);
    while Instant::now() < deadline {
        if pred(&lines.lock().unwrap()) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("{what} 等待超时，G 输出现场：{:?}", lines.lock().unwrap());
}

/// 取首条含 tag 的行中 tag 之后的内容（截到下一个全角括号前；组 id 行形态）
fn after_tag<'a>(lines: &'a [String], tag: &str) -> Option<&'a str> {
    lines
        .iter()
        .find(|l| l.contains(tag))
        .and_then(|l| l.split(tag).nth(1))
        .map(|s| s.split('（').next().unwrap_or(s).trim())
}

/// 成员 join 带重试（G 监听就绪竞争；join 内部含 15s 认证等待窗口）
fn join_group(bin: &str, home: &Path, config: &Path, addr: &str, token: &str) -> String {
    let mut last = String::new();
    for _ in 0..JOIN_ATTEMPTS {
        let out = run_cli(
            bin,
            home,
            &[
                "group",
                "join",
                addr,
                "--token",
                token,
                "--config",
                &config.to_string_lossy(),
            ],
        );
        let text = String::from_utf8_lossy(&out.stdout).to_string()
            + &String::from_utf8_lossy(&out.stderr);
        if out.status.success() {
            return String::from_utf8_lossy(&out.stdout).to_string();
        }
        last = text;
        std::thread::sleep(Duration::from_secs(1));
    }
    panic!("group join 重试 {} 次仍失败：{last}", JOIN_ATTEMPTS);
}

/// 成员表输出中最后一个 role=member 行的首 token（成员按 join 顺序入表，C = 最后加入）
fn last_member_short(stdout: &str) -> String {
    stdout
        .lines()
        .filter(|l| l.contains("role=member"))
        .next_back()
        .and_then(|l| l.trim().split_whitespace().next())
        .expect("成员表无 member 行")
        .to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn group_cli_flow() {
    let bin = env!("CARGO_BIN_EXE_fabric");
    let home_g = temp_home("g");
    let home_b = temp_home("b");
    let home_c = temp_home("c");
    let home_d = temp_home("d");

    // 端口散列偏移（45000 段；quic=base，tcp=base+1，与其它测试段位错开）
    let base = 45000u16 + ((std::process::id() % 250) as u16) * 2;
    let g_tcp = base + 1;

    // --- G：group create（serve [group] 常驻；组口令一次性输出）---
    let g_config = home_g.join("fabric.toml");
    std::fs::write(
        &g_config,
        format!(
            "[identity]\nkey_file = \"{}\"\n\n[listen]\nquic_port = {base}\ntcp_port = {g_tcp}\n\n[discovery]\nmdns = false\n\n[group]\nrole = true\n",
            home_g.join(".fabric").join("g.key").display()
        ),
    )
    .expect("G 配置写入失败");
    let (mut g_child, g_lines) = spawn_g(bin, &g_config, &home_g);
    wait_for(
        &g_lines,
        |ls| {
            after_tag(ls, "PeerId = ").is_some() && after_tag(ls, "请妥善保管）：").is_some()
        },
        "G 启动（PeerId + 组口令输出）",
    );
    let snapshot = || g_lines.lock().unwrap().clone();
    let g_peer_id = after_tag(&snapshot(), "PeerId = ").expect("PeerId 解析").to_string();
    let group_id = after_tag(&snapshot(), "组 id = ").expect("组 id 解析").to_string();
    let token_v1 = after_tag(&snapshot(), "请妥善保管）：").expect("组口令解析").to_string();
    assert_eq!(group_id.len(), 16, "组 id 应为本端短 id（16 hex）");
    assert!(!token_v1.is_empty());
    let g_addr = format!("/ip4/127.0.0.1/tcp/{g_tcp}/p2p/{g_peer_id}");

    // --- 成员配置（join 落盘 [[peer]] 后组命令凭此定位 G）---
    let cfg_b = member_config(&home_b);
    let cfg_c = member_config(&home_c);
    let cfg_d = member_config(&home_d);

    // --- join×2：B、C 凭组口令入组 ---
    let b_out = join_group(bin, &home_b, &cfg_b, &g_addr, &token_v1);
    assert!(b_out.contains("已入组"), "B join 输出缺『已入组』：{b_out}");
    let c_out = join_group(bin, &home_c, &cfg_c, &g_addr, &token_v1);
    assert!(c_out.contains("已入组"), "C join 输出缺『已入组』：{c_out}");

    // --- grant×3：B 两条（第二条含双 TTL），C 一条（= allow add + 池登记同步）---
    let out = assert_ok(
        &run_cli(
            bin,
            &home_b,
            &["group", "grant", "--proto", "/peercap/echo/1.0.0", "--target", "t-b1", "--config", &cfg_b.to_string_lossy()],
        ),
        "B grant t-b1",
    );
    assert!(out.contains("已登记入组池"), "B grant 输出异常：{out}");
    let out = assert_ok(
        &run_cli(
            bin,
            &home_b,
            &[
                "group", "grant", "--proto", "/peercap/tcp/1.0.0", "--target", "t-b2",
                "--usage-ttl", "30s", "--share-ttl", "60s", "--config", &cfg_b.to_string_lossy(),
            ],
        ),
        "B grant t-b2（双 TTL）",
    );
    assert!(out.contains("已登记入组池"));
    let out = assert_ok(
        &run_cli(
            bin,
            &home_c,
            &["group", "grant", "--proto", "/peercap/echo/1.0.0", "--target", "t-c1", "--config", &cfg_c.to_string_lossy()],
        ),
        "C grant t-c1",
    );
    assert!(out.contains("已登记入组池"));

    // --- pool 双口径可见：G（IPC 权威视图）与 B（成员快照）---
    let g_pool = assert_ok(&run_cli(bin, &home_g, &["group", "pool", "--config", &g_config.to_string_lossy()]), "G pool");
    assert!(g_pool.contains("角色 g"), "G pool 应为分组角色视图：{g_pool}");
    for t in ["t-b1", "t-b2", "t-c1"] {
        assert!(g_pool.contains(&format!("target={t}")), "G pool 缺条目 {t}：{g_pool}");
    }
    assert!(g_pool.contains("usage_ttl=30s") && g_pool.contains("share_ttl=60s"), "双 TTL 未登记：{g_pool}");
    assert_eq!(g_pool.matches("role=member").count(), 2, "G pool 成员应为 admin + 2 member：{g_pool}");
    let b_pool = assert_ok(&run_cli(bin, &home_b, &["group", "pool", "--config", &cfg_b.to_string_lossy()]), "B pool");
    assert!(b_pool.contains("角色 member"), "B pool 应为成员快照视图：{b_pool}");
    for t in ["t-b1", "t-b2", "t-c1"] {
        assert!(b_pool.contains(&format!("target={t}")), "B pool 缺条目 {t}：{b_pool}");
    }
    let g_members = assert_ok(&run_cli(bin, &home_g, &["group", "members", "--config", &g_config.to_string_lossy()]), "G members");
    assert!(g_members.contains("role=admin"), "G members 缺 admin（创建者）：{g_members}");
    assert_eq!(g_members.matches("role=member").count(), 2, "G members 应为 2 个成员：{g_members}");

    // --- remove C：条目整批回收（G 侧成员表最后加入者 = C）---
    let c_short = last_member_short(&g_members);
    let out = assert_ok(
        &run_cli(bin, &home_g, &["group", "remove", &c_short, "--config", &g_config.to_string_lossy()]),
        "G remove C",
    );
    assert!(out.contains(&c_short) && out.contains("已移除成员"), "remove 输出异常：{out}");
    let g_pool = assert_ok(&run_cli(bin, &home_g, &["group", "pool", "--config", &g_config.to_string_lossy()]), "remove 后 G pool");
    assert!(!g_pool.contains("target=t-c1"), "C 条目未整批回收：{g_pool}");
    assert!(g_pool.contains("target=t-b1") && g_pool.contains("target=t-b2"), "remove 误伤 B 条目：{g_pool}");

    // --- leave B：自愿退出，本人条目整批回收 ---
    let out = assert_ok(&run_cli(bin, &home_b, &["group", "leave", "--config", &cfg_b.to_string_lossy()]), "B leave");
    assert!(out.contains("已退出组"), "leave 输出异常：{out}");
    let g_pool = assert_ok(&run_cli(bin, &home_g, &["group", "pool", "--config", &g_config.to_string_lossy()]), "leave 后 G pool");
    assert!(!g_pool.contains("target=t-b1") && !g_pool.contains("target=t-b2"), "B 条目未整批回收：{g_pool}");
    assert!(g_pool.contains("成员 1 个"), "leave 后成员应仅剩管理员：{g_pool}");

    // --- rotate：轮换组口令并断开全部成员 ---
    let out = assert_ok(&run_cli(bin, &home_g, &["group", "rotate", "--config", &g_config.to_string_lossy()]), "G rotate");
    let token_v2 = out
        .lines()
        .find(|l| l.contains("请妥善保管）："))
        .and_then(|l| l.split("请妥善保管）：").nth(1))
        .map(|s| s.trim().to_string())
        .expect("rotate 未输出新组口令");
    assert_ne!(token_v1, token_v2, "轮换后组口令应变化");

    // --- 旧口令 join 失败（AUTH-001）---
    let out = run_cli(bin, &home_d, &["group", "join", &g_addr, "--token", &token_v1, "--config", &cfg_d.to_string_lossy()]);
    assert!(!out.status.success(), "旧口令 join 应失败（AUTH-001）");

    // --- 新口令 join 成功 ---
    let d_out = join_group(bin, &home_d, &cfg_d, &g_addr, &token_v2);
    assert!(d_out.contains("已入组"), "新口令 join 失败：{d_out}");
    let g_members = assert_ok(&run_cli(bin, &home_g, &["group", "members", "--config", &g_config.to_string_lossy()]), "rotate 后 G members");
    assert_eq!(g_members.matches("role=member").count(), 1, "rotate 后仅新成员 D 在表：{g_members}");

    // --- 收尾 ---
    let _ = g_child.kill();
    let _ = g_child.wait();
    for h in [&home_g, &home_b, &home_c, &home_d] {
        let _ = std::fs::remove_dir_all(h);
    }
}
