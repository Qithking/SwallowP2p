#![no_main]
use libfuzzer_sys::fuzz_target;
use bytes::BytesMut;
use fabric_convert::frame::Frame;

fuzz_target!(|data: &[u8]| {
    // 任意字节喂给统一帧解码，只断言不 panic（正确性由单元测试覆盖）
    let mut buf = BytesMut::from(data);
    let _ = Frame::decode(&mut buf);
});