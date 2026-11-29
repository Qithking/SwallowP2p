#![no_main]
use libfuzzer_sys::fuzz_target;
use fabric_convert::converters::HttpApiRequest;

fuzz_target!(|data: &[u8]| {
    // 任意 JSON 字节喂给 HTTP 请求信封解析，只断言不 panic
    let _: Result<HttpApiRequest, _> = serde_json::from_slice(data);
});