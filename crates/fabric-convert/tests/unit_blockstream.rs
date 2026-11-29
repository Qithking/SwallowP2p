//! blockstream 模块公开 API 行为缺口补测：
//! Begin::encode → parse 全链 roundtrip（线上 META 帧）、encode_block / encode_ack 线上格式
//! （PF 6.7 附录口径）、normalize_path 对反斜杠分隔符的归一、ResumeKey::new 成功路径。
//! （续传握手 / ACK 窗口 / FS-001~003 错误路径已由 src 内测试覆盖，不重复。）

use fabric_convert::blockstream::{
    encode_ack, encode_block, normalize_path, Begin, ResumeKey, ACK_WINDOW, BLOCK_SIZE,
};
use fabric_convert::frame::FrameKind;

/// Given ResumeKey + Begin::new → When encode 后经线上载荷 parse → Then 字段完整还原，
/// 且 encode 产物为 META 帧（PF 6.7：BEGIN=META 帧 JSON）。
#[test]
fn begin_encode_parse_roundtrip_over_meta_frame() {
    let key = ResumeKey::new("job-42", "docs/report.bin").expect("合法键应成功");
    let begin = Begin::new(&key, 123_456);

    let frame = begin.encode().expect("BEGIN 帧编码应成功");
    assert_eq!(frame.kind, FrameKind::Meta, "BEGIN 必须承载于 META 帧");

    let got = Begin::parse(&frame.payload).expect("合法 BEGIN 载荷应可解析");
    assert_eq!(got.op, "fs-begin");
    assert_eq!(got.job_id, "job-42");
    assert_eq!(got.path, "docs/report.bin");
    assert_eq!(got.total_len, 123_456);
}

/// Given 块与 ACK 的编码产物 → Then 线上格式与 PF 6.7 口径逐字段一致：
/// 块 = DATA 帧 `[0x01][seq u32 LE][sha256 32B][data]`；ACK = ACK 帧 `[watermark u32 LE]`。
#[test]
fn block_and_ack_wire_format() {
    let sha: [u8; 32] = core::array::from_fn(|i| i as u8);
    let frame = encode_block(7, &sha, b"payload-bytes").unwrap();

    assert_eq!(frame.kind, FrameKind::Data, "块必须承载于 DATA 帧");
    let p = frame.payload.as_ref();
    assert_eq!(p[0], 0x01, "首字节为块消息类型 0x01");
    assert_eq!(&p[1..5], &7u32.to_le_bytes(), "seq 为 u32 LE");
    assert_eq!(&p[5..37], &sha, "紧随 32B SHA-256");
    assert_eq!(&p[37..], b"payload-bytes", "余下为块数据");
    assert_eq!(p.len(), 1 + 4 + 32 + 13);

    let ack = encode_ack(9).unwrap();
    assert_eq!(ack.kind, FrameKind::Ack, "ACK 必须承载于 ACK 帧");
    assert_eq!(ack.payload.as_ref(), &9u32.to_le_bytes(), "watermark 为 u32 LE 4 字节");
}

/// Given 含反斜杠分隔符的路径 → When normalize_path → Then 统一归一为 '/'（Windows 侧路径口径）。
#[test]
fn normalize_path_accepts_backslash_separators() {
    assert_eq!(normalize_path("docs\\report\\final.txt").unwrap(), "docs/report/final.txt");
    // 混合分隔符同样归一
    assert_eq!(normalize_path("a/b\\c.txt").unwrap(), "a/b/c.txt");
}

/// Given 合法 job_id 与路径 → When ResumeKey::new → Then job_id 原样保留、路径经规范化
/// （续传键 = (job_id, 规范化路径, 块序号)，PSR-S3-04 口径）。
#[test]
fn resume_key_new_normalizes_path_and_keeps_job_id() {
    let k = ResumeKey::new("job-7", "./docs/./a.txt").expect("合法输入应成功");
    assert_eq!(k.job_id, "job-7");
    assert_eq!(k.path, "docs/a.txt", "路径应去冗余段后规范化");
}

/// Given 常量契约 → Then 块大小 / ACK 窗口与 PF 6.7 现状值一致（上层窗口计算依赖）。
#[test]
fn constants_match_spec_values() {
    assert_eq!(BLOCK_SIZE, 256 * 1024);
    assert_eq!(ACK_WINDOW, 4);
}
