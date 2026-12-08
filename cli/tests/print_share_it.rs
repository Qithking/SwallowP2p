//! M6 批次③ 集成测试：打印网关 PrintGw（PF v1.5 6.15 / §9 / TC-F-B3-03~06）
//!
//! 覆盖：
//! - TC-F-B3-03 list 可见集：open 信封 target="HP-*" → 清单仅 HP-*（Gate 可见集过滤）；
//!   target="*" 全量授权形态 → 全量清单
//! - TC-F-B3-04 submit → job_id → status 三态轮询（queued → printing → done）
//! - TC-F-B3-05 名单外 printer 提交 → PRINT-001（会话继续，后端零提交）；
//!   status 跨会话 job 不可见（PRINT-001，job 限本会话提交集合）
//! - TC-F-B3-06 RPM 滑窗限速等待（governor 等待语义对齐 6.8，延迟断言）
//! - Gate 防枚举入口：allow 条目 target="HP-*" + open 信封 target="*" → open 被拒
//!
//! 组网骨架与 cli/tests/ssh_share_it.rs 同款（两真实节点 + 口令凭据）；打印后端以
//! MockBackend 注入（CupsBackend 强依赖本机打印环境，集成层用 mock 隔离外部性）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use fabric_convert::allowfile::{AllowEntry, AllowFileGate};
use fabric_convert::converters::print::{
    JobState, PrintBackend, PrintGw, PrintGwConfig, PrinterInfo,
};
use fabric_convert::prelude::Registry;
use fabric_node::{AuthConfig, FabricNode, NodeConfig, TokenStore};

use fabric_cli::print_client::PrintClient;

/// 等待节点产出首个环回监听地址（与 ssh_share_it 同款：轮询运行态快照）
async fn wait_listen(node: &Arc<FabricNode>) -> String {
    for _ in 0..150 {
        if let Some(addr) = node.state().listen_addrs.first() {
            return addr.clone();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("提供端 150 次轮询内未就绪监听地址");
}

/// 端口基座（进程内散列；print 独立 54xxx 段，避免与 ssh 52xxx / 其他套件冲突）
fn base_port() -> u16 {
    54000u16 + ((std::process::id() % 200) as u16) * 10
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("print-it-{}-{tag}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn issue_token(dir: &Path, port: u16) -> String {
    let tokens_file = dir.join(format!("tokens-{port}.toml"));
    let mut tokens = TokenStore::load(&tokens_file).expect("token 库加载");
    let (_rec, plaintext) = tokens.create("print-it", false, 3600, None).expect("签发口令");
    drop(tokens);
    plaintext
}

fn node_config(dir: &Path, quic_port: u16, tcp_port: u16) -> NodeConfig {
    NodeConfig {
        quic_port,
        tcp_port,
        mdns: false,
        dht: false,
        key_file: Some(dir.join(format!("ed25519-{tcp_port}.key"))),
        allow_file: Some(dir.join(format!("allow-{tcp_port}.toml"))),
        auth: AuthConfig { tokens_file: Some(dir.join(format!("tokens-{tcp_port}.toml"))) },
        ..NodeConfig::default()
    }
}

/// 两节点组网：C（提供端：MockBackend PrintGw + Gate 白名单 + 双栈监听）
/// 与 A（消费端，无监听端口、口令验证）。返回（A, C, dial 地址, backend 句柄）。
async fn setup_two_nodes(
    dir: &Path,
    base: u16,
    entries: Vec<AllowEntry>,
    rpm: u32,
) -> (Arc<FabricNode>, Arc<FabricNode>, String, Arc<MockBackend>) {
    let plaintext = issue_token(dir, base + 1);
    let backend = Arc::new(MockBackend::default());
    let mut pcfg = PrintGwConfig::with_backend(backend.clone() as Arc<dyn PrintBackend>);
    pcfg.rpm = rpm;
    pcfg.rate_window = Duration::from_millis(400);
    let mut registry = Registry::new();
    registry.register(Arc::new(PrintGw::new(pcfg))).unwrap();
    let (a, _ae) = FabricNode::new(node_config(dir, 0, 0), None, Registry::new()).unwrap();
    let gate = AllowFileGate::from_entries(entries);
    let (c, _ce) =
        FabricNode::new(node_config(dir, base, base + 1), Some(Arc::new(gate)), registry).unwrap();
    let c_addr = wait_listen(&c).await;
    let dial_addr = format!("{c_addr}/p2p/{}", c.peer_id());
    let c_short = fabric_node::short_id_of(&c.peer_id()).expect("C 短 id 派生");
    a.add_credential(&c_short, &dial_addr, &plaintext, "print-c");
    a.dial(&dial_addr).await.unwrap();
    a.wait_connected(&c.peer_id(), Duration::from_secs(10)).await.unwrap();
    (a, c, dial_addr, backend)
}

/// Mock 打印后端：两台打印机（HP-LaserJet-1 默认 idle / Canon-MX922 ready）；
/// submit 记录提交计数（名单外 PRINT-001 断言零提交），status 按询问次数推进三态
#[derive(Default)]
struct MockBackend {
    submit_count: AtomicUsize,
    status_asks: Mutex<HashMap<String, usize>>,
}

#[async_trait]
impl PrintBackend for MockBackend {
    async fn list(&self) -> Result<Vec<PrinterInfo>, String> {
        Ok(vec![
            PrinterInfo { name: "HP-LaserJet-1".into(), is_default: true, status: "idle".into() },
            PrinterInfo { name: "Canon-MX922".into(), is_default: false, status: "ready".into() },
        ])
    }

    async fn submit(&self, printer: &str, title: &str, _mime: &str, data: &[u8]) -> Result<String, String> {
        self.submit_count.fetch_add(1, Ordering::SeqCst);
        Ok(format!("job-{printer}-{title}-{}", data.len()))
    }

    async fn status(&self, job_id: &str) -> Result<JobState, String> {
        let n = {
            let mut g = self.status_asks.lock().unwrap();
            let e = g.entry(job_id.to_string()).or_insert(0);
            *e += 1;
            *e
        };
        Ok(match n {
            1 => JobState::Queued,
            2 => JobState::Printing,
            _ => JobState::Done,
        })
    }
}

/// TC-F-B3-03：list 可见集随 open 信封 target（名单模式）过滤——"HP-*" 仅 1 台；"*" 全量 2 台
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn print_list_visible_set_follows_gate_mode() {
    let dir = temp_dir("list");
    let (a, _c, dial, _b) = setup_two_nodes(
        &dir,
        base_port(),
        vec![AllowEntry::new("*", "/peercap/print/1.0.0").with_target("HP-*")],
        0,
    )
    .await;
    let mut cli = PrintClient::connect(&a, &dial, "HP-*", Duration::from_secs(10))
        .await
        .expect("名单形态 open 须通过");
    let ps = cli.list().await.expect("list");
    assert_eq!(ps.len(), 1, "HP-* 名单下 Gate 可见集仅 1 台");
    assert_eq!(ps[0].name, "HP-LaserJet-1");
    assert!(ps[0].is_default);

    // 全量授权形态（独立组网，条目 target="*"）：清单 2 台
    let (a2, _c2, dial2, _b2) = setup_two_nodes(
        &dir,
        base_port() + 2,
        vec![AllowEntry::new("*", "/peercap/print/1.0.0").with_target("*")],
        0,
    )
    .await;
    let mut cli2 = PrintClient::connect(&a2, &dial2, "*", Duration::from_secs(10))
        .await
        .expect("全量形态 open 须通过");
    let ps2 = cli2.list().await.expect("list 全量");
    assert_eq!(ps2.len(), 2, "全量授权形态清单 2 台");
}

/// TC-F-B3-04：submit → job_id → status 三态轮询（queued → printing → done）
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn print_submit_then_status_lifecycle() {
    let dir = temp_dir("lifecycle");
    let (a, _c, dial, _b) = setup_two_nodes(
        &dir,
        base_port() + 4,
        vec![AllowEntry::new("*", "/peercap/print/1.0.0").with_target("HP-*")],
        0,
    )
    .await;
    let mut cli = PrintClient::connect(&a, &dial, "HP-*", Duration::from_secs(10))
        .await
        .expect("open");
    let job = cli
        .submit("HP-LaserJet-1", "it-title", "application/octet-stream", b"payload")
        .await
        .expect("名单内提交须成功");
    assert!(job.contains("HP-LaserJet-1"), "job id 须回传（mock 后端编号含 printer 名）");
    assert_eq!(cli.status(&job).await.unwrap(), JobState::Queued);
    assert_eq!(cli.status(&job).await.unwrap(), JobState::Printing);
    assert_eq!(cli.status(&job).await.unwrap(), JobState::Done);
}

/// TC-F-B3-05：名单外 printer 提交 → PRINT-001（后端零提交 + 会话继续）；
/// status 跨会话 job 不可见（PRINT-001，job 限本会话提交集合）
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn print_submit_outside_list_denied_and_session_continues() {
    let dir = temp_dir("outside");
    let (a, _c, dial, backend) = setup_two_nodes(
        &dir,
        base_port() + 6,
        vec![AllowEntry::new("*", "/peercap/print/1.0.0").with_target("HP-*")],
        0,
    )
    .await;
    let mut cli = PrintClient::connect(&a, &dial, "HP-*", Duration::from_secs(10))
        .await
        .expect("open");

    // 名单外提交：PRINT-001，后端零提交
    let err = cli
        .submit("Canon-MX922", "t", "application/octet-stream", b"x")
        .await
        .unwrap_err();
    assert!(err.contains("PRINT-001"), "名单外提交须 PRINT-001：{err}");
    assert_eq!(backend.submit_count.load(Ordering::SeqCst), 0, "名单外零后端提交");

    // 会话继续：名单内提交成功（对齐 HTTP-002「裁决失败不断会话」口径）
    let job = cli
        .submit("HP-LaserJet-1", "ok", "application/octet-stream", b"ok")
        .await
        .expect("名单内提交须成功");
    assert_eq!(cli.status(&job).await.unwrap(), JobState::Queued);
    assert_eq!(backend.submit_count.load(Ordering::SeqCst), 1);

    // 跨会话 status 不可见：新子流会话查询上述 job → PRINT-001
    let mut cli2 = PrintClient::connect(&a, &dial, "HP-*", Duration::from_secs(10))
        .await
        .expect("第二次 open");
    let err2 = cli2.status(&job).await.unwrap_err();
    assert!(err2.contains("PRINT-001"), "跨会话 status 须 PRINT-001：{err2}");
}

/// TC-F-B3-06：RPM 滑窗限速等待语义（governor 等待，对齐 6.8 口径）——rpm=2 时第 3 请求须等待
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn print_rpm_sliding_window_delays_third() {
    let dir = temp_dir("rpm");
    let (a, _c, dial, _b) = setup_two_nodes(
        &dir,
        base_port() + 8,
        vec![AllowEntry::new("*", "/peercap/print/1.0.0").with_target("HP-*")],
        2, // rpm=2 / 400ms 滑窗
    )
    .await;
    let mut cli = PrintClient::connect(&a, &dial, "HP-*", Duration::from_secs(10))
        .await
        .expect("open");
    let t0 = Instant::now();
    for i in 0..3 {
        cli.submit("HP-LaserJet-1", &format!("r{i}"), "application/octet-stream", b"p")
            .await
            .expect("submit");
    }
    let el = t0.elapsed();
    assert!(el >= Duration::from_millis(380), "RPM=2 第 3 请求须等待滑窗（实际 {el:?}）");
}

/// Gate 防枚举入口：allow 条目 target="HP-*" + open 信封 target="*" → open 被拒
/// （条目 "HP-*" vs 请求 "*" 不命中，PF 7.4.2 可见集不扩大）
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn print_gate_rejects_wildcard_open_when_list_scoped() {
    let dir = temp_dir("gate");
    let (a, _c, dial, _b) = setup_two_nodes(
        &dir,
        base_port() + 10,
        vec![AllowEntry::new("*", "/peercap/print/1.0.0").with_target("HP-*")],
        0,
    )
    .await;
    let res = PrintClient::connect(&a, &dial, "*", Duration::from_secs(10)).await;
    assert!(res.is_err(), "名单条目 HP-* 不授权 target=*（防枚举入口）");
}
