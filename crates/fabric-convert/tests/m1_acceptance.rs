//! M1 验收语义的独立核验（不依赖网络）：
//! - AC-M1-02 未认证流量洪水 → 超限断连（NET-003）
//! - AC-M1-03 无 Gate → 一切共享被拒（默认拒绝内置）
//! - FR-SESS-04 违规 3 次断开 / FR-SESS-02 帧契约 / FR-SESS-03 背压
//! - FR-CONV-01 注册表重名拒绝 / FR-GATE-06 allow.toml

use std::sync::Arc;
use std::time::Duration;

use bytes::BufMut;
use fabric_convert::prelude::*;

#[test]
fn ac_m1_02_flood_exceeds_budget() {
    let mut s = BudgetState::new();
    let b = UnauthBudget::default();
    // 9 帧小包：第 9 帧超 8 帧上限
    let mut verdict = BudgetVerdict::Allowed;
    for i in 0..9 {
        verdict = s.charge(&b, 16);
        if i < 7 {
            assert_eq!(verdict, BudgetVerdict::Allowed);
        }
    }
    assert_eq!(verdict, BudgetVerdict::Exceeded);
    // 64 KiB 洪水：一次超过
    let mut s2 = BudgetState::new();
    assert_eq!(s2.charge(&b, 64 * 1024 + 1), BudgetVerdict::Exceeded);
}

#[test]
fn ac_m1_03_default_deny_everything() {
    let gate = DefaultDenyGate;
    let protos = [
        "/peercap/tcp/1.0.0",
        "/peercap/udp/1.0.0",
        "/peercap/uds/1.0.0",
        "/peercap/serial/1.0.0",
        "/peercap/cast/1.0.0",
        "/peercap/fs/1.0.0",
    ];
    for p in protos {
        let req = StreamRequest::subflow(PeerId::new("12D3KooWAnyone"), p);
        assert!(matches!(gate.admit(&req), GateDecision::Deny { .. }));
    }
}

#[test]
fn fr_sess_04_violation_pipeline() {
    // 帧违规 → 计数 → 3 次断连（NET-003）
    let mut tracker = ViolationTracker::new();
    let mut buf = bytes::BytesMut::new();
    // 非法 kind 帧
    buf.put_u32_le(0);
    buf.put_u8(0x7f);
    buf.put_u8(0x00);
    let mut strikes = 0;
    for _ in 0..3 {
        assert!(Frame::decode(&mut buf).is_err());
        strikes = tracker.record();
    }
    assert!(tracker.should_disconnect());
    assert_eq!(strikes, MAX_VIOLATIONS);
}

#[test]
fn fr_sess_02_frame_contract() {
    // 契约常量：1 MiB / 五种 kind / 两种 flags
    assert_eq!(fabric_convert::frame::MAX_PAYLOAD_BYTES, 1024 * 1024);
    assert_eq!(fabric_convert::frame::HEADER_LEN, 6);
    assert_eq!(FrameKind::Data.to_u8(), 0x01);
    assert_eq!(FrameKind::Close.to_u8(), 0x02);
    assert_eq!(FrameKind::Ack.to_u8(), 0x03);
    assert_eq!(FrameKind::Ping.to_u8(), 0x04);
    assert_eq!(FrameKind::Meta.to_u8(), 0x05);
    // URGENT 控制帧优先投递语义：标志位可表达
    let urgent = Frame::new(FrameKind::Close, FLAG_URGENT, b"bye".to_vec()).unwrap();
    assert!(urgent.is_urgent());
}

#[tokio::test]
async fn fr_sess_03_bounded_channel_cap() {
    // 写侧 1 MiB 有界通道：超容量 try_send 拒绝（背压语义）
    let (tx, mut rx) = frame_channel(1024);
    tx.try_send(Frame::data(vec![0u8; 512]).unwrap()).unwrap();
    assert_eq!(
        tx.try_send(Frame::data(vec![0u8; 1024]).unwrap()),
        Err(fabric_convert::backpressure::TrySendError::Full)
    );
    let _ = rx.recv().await.unwrap();
    // 释放后可再发 1024
    tx.try_send(Frame::data(vec![0u8; 1024]).unwrap()).unwrap();
}

#[test]
fn fr_conv_01_registry_guards() {
    struct C;
    #[async_trait::async_trait]
    impl Converter for C {
        fn proto(&self) -> &str {
            "/peercap/x/1.0.0"
        }
        fn describe(&self) -> String {
            "x".into()
        }
        async fn open(
            &self,
            _ctx: fabric_convert::converter::SessionCtx,
            _io: fabric_convert::converter::SessionIo,
        ) -> Result<(), FabricError> {
            Ok(())
        }
        fn abort(&self, _session_id: &str) {}
    }
    let mut r = Registry::new();
    r.register(Arc::new(C)).unwrap();
    assert!(r.register(Arc::new(C)).is_err(), "重名注册拒绝");
}

#[test]
fn fr_gate_06_allow_file_semantics() {
    let g = AllowFileGate::from_entries(vec![AllowEntry::new("12D3KooWPeer", "/peercap/tcp/1.0.0")
        .with_target("127.0.0.1:*")]);
    assert_eq!(
        g.admit(&StreamRequest::op(
            PeerId::new("12D3KooWPeer"),
            "/peercap/tcp/1.0.0",
            "open",
            "127.0.0.1:9090"
        )),
        GateDecision::Allow
    );
    assert!(matches!(
        g.admit(&StreamRequest::subflow(PeerId::new("12D3KooWPeer"), "/peercap/udp/1.0.0")),
        GateDecision::Deny { .. }
    ));
    // 周期复核默认 30s（FR-GATE-03③）
    assert_eq!(g.recheck_interval(), Duration::from_secs(30));
}
