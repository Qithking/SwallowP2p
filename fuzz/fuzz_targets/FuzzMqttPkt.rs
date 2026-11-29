#![no_main]
use libfuzzer_sys::fuzz_target;
use fabric_convert::converters::mqtt::{
    decode_varint, extract_packet, parse_publish, parse_subscribe, parse_unsubscribe,
};

fuzz_target!(|data: &[u8]| {
    // 任意字节喂给 MQTT 报文解析面（varint/报文提取/订阅/退订/发布），只断言不 panic
    let _ = decode_varint(data);
    let mut buf = data.to_vec();
    let _ = extract_packet(&mut buf);
    if let Some((&b1, body)) = data.split_first() {
        let _ = parse_subscribe(body);
        let _ = parse_unsubscribe(body);
        let _ = parse_publish(b1, body);
    }
});