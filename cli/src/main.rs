//! fabric bin 薄入口：全部实现位于 lib（fabric_cli crate），此处仅接线命令分派。
//! 退出码语义保持拆分前口径：`run()` 返回 `Result<()>`，Ok → 退出码 0，
//! Err 经 main 的 Termination 以 Debug 形式打印并以退出码 1 结束。

use anyhow::Result;

#[tokio::main]
async fn main() -> Result<()> {
    fabric_cli::run().await
}
