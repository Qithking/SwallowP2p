//! 回环吞吐基线（M4 性能加固与基线入库）：字节经帧通道透传的编解码吞吐。
//!
//! 测的是 fabric-convert 的 pub 可达面：`Frame` / `FrameCodec`（PF 附录 B 统一帧）。
//! 底层数据搬运核心 `pump_stream_to_io` 为 `pub(crate)`，benches/ 集成基准不可达，
//! 故以「构造 DATA 帧 → 编码 → 解码」等价刻画「1 MiB 块经帧通道搬运」的吞吐上界。

use bytes::{Bytes, BytesMut};
use criterion::{black_box, criterion_group, criterion_main, BatchSize, Criterion, Throughput};
use fabric_convert::frame::{Frame, FrameCodec, MAX_PAYLOAD_BYTES};
use tokio_util::codec::{Decoder, Encoder};

/// 单个 1 MiB DATA 帧的载荷吞吐（每个 op 处理满帧 1 MiB）
fn bench_frame_codec(c: &mut Criterion) {
    // 一次性构造 1 MiB 满帧；Bytes clone 为 O(1) 引用计数，不计入迭代阻塞点
    let payload: Bytes = vec![0x5au8; MAX_PAYLOAD_BYTES].into();
    let frame = Frame::data(payload).expect("1 MiB 合法");

    let mut g = c.benchmark_group("frame_codec");
    g.throughput(Throughput::Bytes(MAX_PAYLOAD_BYTES as u64));

    // 编码：6 字节帧头 + 1 MiB 载荷 → BytesMut（memcpy 主导）
    g.bench_function("encode_1MiB_data_frame", |b| {
        b.iter(|| {
            let mut dst = BytesMut::new();
            FrameCodec
                .encode(black_box(frame.clone()), &mut dst)
                .expect("编码");
            black_box(dst);
        });
    });

    // 解码：已编码的完整帧 → Frame（split_to 指针搬迁 + freeze，不重拷贝载荷）
    g.bench_function("decode_1MiB_data_frame", |b| {
        b.iter_batched(
            || {
                let mut buf = BytesMut::new();
                FrameCodec
                    .encode(frame.clone(), &mut buf)
                    .expect("编码");
                buf
            },
            |mut buf| {
                let out = FrameCodec
                    .decode(&mut buf)
                    .expect("解码")
                    .expect("完整帧");
                black_box(out);
            },
            BatchSize::LargeInput,
        );
    });

    // 往返：编码 → 解码，等价于「1 MiB 块经帧通道透传」的编解码搬运
    g.bench_function("roundtrip_1MiB_data_frame", |b| {
        b.iter(|| {
            let mut buf = BytesMut::new();
            FrameCodec
                .encode(black_box(frame.clone()), &mut buf)
                .expect("编码");
            let out = FrameCodec
                .decode(&mut buf)
                .expect("解码")
                .expect("完整帧");
            black_box(out);
        });
    });

    g.finish();
}

criterion_group!(benches, bench_frame_codec);
criterion_main!(benches);