#![no_main]
use libfuzzer_sys::fuzz_target;
use fabric_convert::blockstream::Begin;

fuzz_target!(|data: &[u8]| {
    // 任意 JSON 字节喂给 BEGIN 信封解析，只断言不 panic
    let _ = Begin::parse(data);
});