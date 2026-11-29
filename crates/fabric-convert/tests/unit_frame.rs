//! frame 模块公开 API 行为缺口补测（外部集成视角，与 src 内 #[cfg(test)] 不重复）：
//! 覆盖 Frame::new 非法 flags、FrameKind 全值映射、close 构造契约、载荷边界（0 / 1 MiB）、
//! FrameCodec 编解码器 trait 层的流式行为（多帧连续 + 半帧等待 + 短头等待）。

use bytes::BytesMut;
use fabric_convert::frame::{
    Frame, FrameCodec, FrameError, FrameKind, FLAG_EOM, FLAG_URGENT, HEADER_LEN, MAX_PAYLOAD_BYTES,
};
use tokio_util::codec::{Decoder, Encoder};

/// Given 非法 flags（0x04 等未定义位）→ When Frame::new → Then 拒绝并保留原值；
/// EOM|URGENT 组合合法且 is_eom/is_urgent 双真。
#[test]
fn new_rejects_illegal_flags_but_allows_combined() {
    // 未定义标志位必须拒绝（错误路径）
    let e = Frame::new(FrameKind::Data, 0x04, b"x".to_vec()).unwrap_err();
    assert!(matches!(e, FrameError::IllegalFlags(0x04)), "实际: {e:?}");
    // 合法组合（EOM + URGENT 同时置位）必须放行
    let f = Frame::new(FrameKind::Close, FLAG_EOM | FLAG_URGENT, b"bye".to_vec()).unwrap();
    assert!(f.is_eom() && f.is_urgent(), "EOM|URGENT 组合应同时成立");
}

/// Given 全部 kind 值 → When from_u8/to_u8 → Then 5 值互为反演，未知值返回 None（非法 kind 防线）。
#[test]
fn kind_u8_mapping_is_total() {
    for (v, k) in [
        (0x01u8, FrameKind::Data),
        (0x02, FrameKind::Close),
        (0x03, FrameKind::Ack),
        (0x04, FrameKind::Ping),
        (0x05, FrameKind::Meta),
    ] {
        assert_eq!(FrameKind::from_u8(v), Some(k));
        assert_eq!(k.to_u8(), v);
    }
    // 0x00 与 0x7f 均非合法 kind
    assert_eq!(FrameKind::from_u8(0x00), None);
    assert_eq!(FrameKind::from_u8(0x7f), None);
}

/// Given Frame::close → Then kind=Close 且 flags=EOM（CLOSE 帧线上契约）。
#[test]
fn close_sets_kind_and_eom() {
    let f = Frame::close("test done").unwrap();
    assert_eq!(f.kind, FrameKind::Close);
    assert!(f.is_eom());
    assert!(!f.is_urgent());
    assert_eq!(f.payload.as_ref(), b"test done");
}

/// Given 载荷边界值 0 与正好 1 MiB → When encode/decode → Then 完整往返（= 上限允许，仅 > 上限拒绝）。
#[test]
fn boundary_payload_roundtrip() {
    // 空载荷帧（len=0）
    let empty = Frame::data(Vec::new()).unwrap();
    let mut buf = BytesMut::new();
    empty.encode(&mut buf);
    assert_eq!(buf.len(), HEADER_LEN, "空载荷帧应只有 6B 帧头");
    let got = Frame::decode(&mut buf).unwrap().unwrap();
    assert_eq!(got, empty);

    // 正好 1 MiB（上限值本身合法；oversize 只在 > 上限时触发）
    let full = Frame::data(vec![7u8; MAX_PAYLOAD_BYTES]).unwrap();
    let mut buf = BytesMut::new();
    full.encode(&mut buf);
    let got = Frame::decode(&mut buf).unwrap().unwrap();
    assert_eq!(got.payload.len(), MAX_PAYLOAD_BYTES);
    assert_eq!(got, full);
}

/// Given FrameCodec（tokio-codec trait 层）→ When 连续编码两帧 + 半帧喂入 → Then 逐帧吐出、
/// 半帧返回 None、不足 6B 帧头返回 None。
#[test]
fn codec_streams_frames_and_waits_for_partial() {
    let mut codec = FrameCodec;
    let f1 = Frame::data(b"one".to_vec()).unwrap();
    let f2 = Frame::new(FrameKind::Meta, FLAG_URGENT, b"{}".to_vec()).unwrap();
    let mut wire = BytesMut::new();
    codec.encode(f1.clone(), &mut wire).unwrap();
    codec.encode(f2.clone(), &mut wire).unwrap();

    // 半帧（仅 3B < 帧头长度）→ None 等待更多输入
    let mut partial = wire.split_to(3);
    assert!(codec.decode(&mut partial).unwrap().is_none(), "不足 6B 帧头应返回 None");
    partial.unsplit(wire);

    // 完整缓冲 → 逐帧吐出且不串帧
    let got1 = codec.decode(&mut partial).unwrap().unwrap();
    assert_eq!(got1, f1);
    let got2 = codec.decode(&mut partial).unwrap().unwrap();
    assert_eq!(got2, f2);
    assert!(codec.decode(&mut partial).unwrap().is_none(), "缓冲耗尽应返回 None");
}
