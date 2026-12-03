//! 批次③ GUI 冒烟共享端（临时协作冒烟用，冒烟后删除——不入版本库）。
//!
//! 拓扑：共享端 = 外部 FabricNode（端口 4002，mdns 关）→ AUTH 拨入 GUI 内嵌节点
//! （127.0.0.1:4001，凭据 = GUI 首页临时口令）。provide 注册 channel = 本端
//! short_id + 假帧注入（整帧颜色随帧序红绿蓝循环的 720p JPEG @15fps——绕过
//! TCC 真采集）。验证目标 = GUI watch 渲染窗链路：设备页点「观看屏幕」→
//! castWatch 拨号 → 帧流 → CastWatchWindow Image.memory 渲染动态画面。

use std::sync::Arc;
use std::time::Duration;

use fabric::{
    AllowEntry, AllowFileGate, AuthConfig, CastConfig, CastHub, FabricNode, NodeConfig,
    PeerSection, Registry, StreamCast, short_id_of,
};

/// GUI 节点常量（runtime.json + tokens.toml 实证；GUI 重启后口令轮换须更新）
const GUI_PEER_ID: &str = "12D3KooWMkXu2CB6cQfnK5gEyNf7b4CwyumtgRLiYjQec5cnqWTT";
const GUI_SHORT: &str = "58ad2f79730d3f5b";
const GUI_TOKEN: &str = "f113d972";

fn gui_addr() -> String {
    format!("/ip4/127.0.0.1/udp/4001/quic-v1/p2p/{GUI_PEER_ID}")
}

#[tokio::test(flavor = "multi_thread")]
async fn smoke_provider_fake_frames() {
    let dir = std::env::temp_dir().join(format!("cast-smoke-provider-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = NodeConfig {
        quic_port: 4002,
        tcp_port: 4002,
        mdns: false,
        key_file: Some(dir.join("ed25519.key")),
        ipc_sock: Some(dir.join("ipc.sock")),
        auth: AuthConfig { tokens_file: Some(dir.join("tokens.toml")) },
        peers: vec![PeerSection {
            id: GUI_SHORT.into(),
            addr: gui_addr(),
            token: GUI_TOKEN.into(),
            name: "gui".into(),
        }],
        ..NodeConfig::default()
    };
    let hub = Arc::new(CastHub::new());
    let mut registry = Registry::new();
    registry
        .register(Arc::new(StreamCast::with_hub(CastConfig::default(), hub.clone())))
        .unwrap();
    // 放行 Gate（模拟"已授权共享端"）：测试进程未注册 Gate 时基座默认拒绝一切共享
    // （FR-GATE-08），GUI 的观看请求会被 NET-001 拒绝——显式放行 GUI 对 cast 的 watch
    let gate = AllowFileGate::from_entries(vec![
        AllowEntry::new(GUI_PEER_ID, "/peercap/cast/1.0.0").with_target("*"),
    ]);
    let (node, _rx) = FabricNode::new(cfg, Some(Arc::new(gate)), registry).unwrap();
    let short = short_id_of(&node.peer_id()).unwrap();
    println!("[共享端] 节点就绪 short_id={short}");

    // provide 注册 channel=本端 short_id + 假帧注入线程：
    // 观众（GUI）未接入时 broadcast 无 receiver → send Err 属常态，丢帧继续
    let (sink, mut _fb, mut _ev) = hub.provide(&short).unwrap();
    std::thread::spawn(move || {
        for i in 0u32.. {
            let phase = ((i % 90) / 30) as u8; // 0 红 / 1 绿 / 2 蓝，各 30 帧（@15fps 每 2s 换色）
            let color = match phase {
                0 => image::Rgba([220, 30, 30, 255]),
                1 => image::Rgba([30, 220, 30, 255]),
                _ => image::Rgba([30, 30, 220, 255]),
            };
            let img = image::RgbaImage::from_pixel(1280, 720, color);
            let mut jpeg = Vec::new();
            let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 70);
            if enc.encode_image(&image::DynamicImage::ImageRgba8(img)).is_err() {
                break;
            }
            let _ = sink.send(jpeg);
            std::thread::sleep(Duration::from_millis(66));
        }
    });

    // AUTH 拨入 GUI（观众冒烟同款）：GUI 侧 grants 登记 → 设备页消费端树出现本端 cast 行
    node.dial(&gui_addr()).await.unwrap();
    println!("[共享端] 已拨入 GUI，等 AUTH 验证（GUI 设备页应出现本端 cast 授权行）");
    tokio::time::sleep(Duration::from_secs(5)).await;

    // 保持 600s 供 GUI 操作：设备页 → 连接设备 tab → 展开本端行 → 屏幕共享子行 → 「观看屏幕」
    for left in (1..=60).rev() {
        println!(
            "[共享端] 保持中，剩余 {}0s（GUI 设备页 → 连接设备 tab → 展开 992c-eaa… 行 → 屏幕共享子行 → 观看屏幕）",
            left
        );
        tokio::time::sleep(Duration::from_secs(10)).await;
    }
    println!("[共享端] 结束（GUI 观看窗应弹对端断开提示/画面定格）");
}
