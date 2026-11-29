#![no_main]
use libfuzzer_sys::fuzz_target;
use fabric_convert::converters::{cast::CastOp, parse_frame_header, Feedback};

fuzz_target!(|data: &[u8]| {
    // 任意字节喂给 CAST 解析面（角色信封 / 12B 帧头 / 16B 反馈帧），只断言不 panic
    let _: Result<CastOp, _> = serde_json::from_slice(data);
    let _ = parse_frame_header(data);
    let _ = Feedback::decode(data);
});