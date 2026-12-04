//! 构建资产提取器：输出 fabric.h 头文件文本（CI 打包 FFI 资产用）
//! 用法：cargo run --release -p fabric-ffi --example extract_header > fabric.h
fn main() {
    print!("{}", fabric_ffi::header::FABRIC_H);
}
