//! print 客户端（cli print 命令族，PF v1.5 §6.15/§9）：开一条 /peercap/print/1.0.0 子流
//! （open 信封 target = 打印机名单模式，与对端 allow 条目一致，如 "HP-*" 或 "*"），
//! 逐请求 JSON 信封交互（FrameCodec + EOM，对齐 6.8 HttpGw 线上契约）。
//!
//! 一次命令 = 一条子流会话：connect → list/submit/status → 会话结束（子流随命令进程关闭）。

use std::time::Duration;

use fabric_convert::converter::RawStream;
use fabric_convert::converters::print::{JobState, PrintRequest, PrintResponse, PrinterInfo};
use fabric_convert::frame::{Frame, FrameKind, FrameCodec, FLAG_EOM, MAX_PAYLOAD_BYTES};
use fabric_node::FabricNode;
use futures::{SinkExt, StreamExt};
use tokio_util::codec::{FramedRead, FramedWrite};

type Reader = FramedRead<tokio::io::ReadHalf<RawStream>, FrameCodec>;
type Writer = FramedWrite<tokio::io::WriteHalf<RawStream>, FrameCodec>;

/// print 客户端会话（open 就绪后的子流读写端）
pub struct PrintClient {
    reader: Reader,
    writer: Writer,
    idle: Duration,
}

impl PrintClient {
    /// 连接对端 print 网关：target = 打印机名单模式（须与对端 allow 条目 target 一致，
    /// 否则 Gate 拒绝；缺省 "*" 全量授权形态）
    pub async fn connect(
        node: &FabricNode,
        via_addr: &str,
        target: &str,
        timeout: Duration,
    ) -> Result<Self, String> {
        let io = node
            .open_tunnel_stream(via_addr, "/peercap/print/1.0.0", target, timeout)
            .await
            .map_err(|e| format!("print 子流 open 失败: {e}"))?;
        Ok(Self { reader: io.reader, writer: io.writer, idle: timeout })
    }

    /// 枚举对端 Gate 可见打印机（名单模式过滤后的可见集，名单外不进清单）
    pub async fn list(&mut self) -> Result<Vec<PrinterInfo>, String> {
        let resp = self
            .roundtrip(&PrintRequest::list(), b"")
            .await?;
        // 先提取 error 再 move printers 字段（避免 partial move 后借用冲突）
        let err = resp.error;
        resp.printers.ok_or_else(|| resp_error(err))
    }

    /// 提交打印任务（数据 ≤ 单任务上限，网关侧 16 MiB）返回 job_id
    pub async fn submit(
        &mut self,
        printer: &str,
        title: &str,
        mime: &str,
        data: &[u8],
    ) -> Result<String, String> {
        let req = PrintRequest {
            op: "submit".into(),
            printer: printer.into(),
            title: title.into(),
            mime: mime.into(),
            data_len: data.len(),
            job_id: String::new(),
        };
        let resp = self.roundtrip(&req, data).await?;
        let err = resp.error;
        resp.job_id.ok_or_else(|| resp_error(err))
    }

    /// 查询打印任务状态（仅本会话提交的任务可见）
    pub async fn status(&mut self, job_id: &str) -> Result<JobState, String> {
        let resp = self
            .roundtrip(&PrintRequest::status(job_id), b"")
            .await?;
        let err = resp.error;
        resp.state.ok_or_else(|| resp_error(err))
    }

    /// 单请求-响应：META 信封 +（submit）DATA 帧序列（分块 ≤ MAX_PAYLOAD_BYTES，末帧 EOM）
    async fn roundtrip(&mut self, req: &PrintRequest, data: &[u8]) -> Result<PrintResponse, String> {
        let meta = serde_json::to_vec(req).map_err(|e| format!("请求信封序列化失败: {e}"))?;
        self.writer
            .send(Frame::new(FrameKind::Meta, 0, meta).map_err(|e| e.to_string())?)
            .await
            .map_err(|e| format!("发送请求失败: {e}"))?;
        // DATA 帧序列：末帧 EOM（空数据不发 DATA 帧）
        let mut chunks = data.chunks(MAX_PAYLOAD_BYTES).peekable();
        while let Some(chunk) = chunks.next() {
            let last = chunks.peek().is_none();
            let flags = if last { FLAG_EOM } else { 0 };
            self.writer
                .send(
                    Frame::new(FrameKind::Data, flags, chunk.to_vec())
                        .map_err(|e| e.to_string())?,
                )
                .await
                .map_err(|e| format!("发送数据失败: {e}"))?;
        }
        self.writer
            .flush()
            .await
            .map_err(|e| format!("发送刷新失败: {e}"))?;
        // 读响应 META（对端 CLOSE / 空闲超时 / 协议违规均转错误语义）
        let f = tokio::time::timeout(self.idle, self.reader.next())
            .await
            .map_err(|_| "print 响应超时".to_string())?
            .ok_or_else(|| "对端关闭连接".to_string())?
            .map_err(|e| format!("帧解码失败: {e}"))?;
        match f.kind {
            FrameKind::Meta => {
                serde_json::from_slice::<PrintResponse>(&f.payload)
                    .map_err(|e| format!("响应信封非法: {e}"))
            }
            FrameKind::Close => {
                Err(String::from_utf8_lossy(&f.payload).into_owned())
            }
            _ => Err("print 响应须为 META 信封".into()),
        }
    }
}

/// 错误信封兜底文案（PRINT-00x 语义已在 error 字段）
fn resp_error(err: Option<String>) -> String {
    err.unwrap_or_else(|| "print 请求失败".into())
}

// ---------- 单测（2026-11-30 缺口补齐：信封契约与错误兜底文案） ----------

#[cfg(test)]
mod tests {
    use super::*;

    /// 错误兜底文案：错误信封缺失时统一提示
    #[test]
    fn resp_error_falls_back_when_missing() {
        assert_eq!(resp_error(None), "print 请求失败");
        assert_eq!(resp_error(Some("PRINT-001 ...".into())), "PRINT-001 ...");
    }

    /// 请求/响应信封 serde 往返（线上 JSON 契约，对齐 6.8 HttpGw 信封形态）
    #[test]
    fn envelope_serde_roundtrip() {
        let req = PrintRequest {
            op: "submit".into(),
            printer: "HP-LaserJet-1".into(),
            title: "report".into(),
            mime: "application/pdf".into(),
            data_len: 3,
            job_id: String::new(),
        };
        let back: PrintRequest =
            serde_json::from_str(&serde_json::to_string(&req).unwrap()).unwrap();
        assert_eq!(back.op, "submit");
        assert_eq!(back.data_len, 3);

        let resp = PrintResponse {
            ok: true,
            error: None,
            printers: None,
            job_id: Some("job-1".into()),
            state: None,
        };
        let back: PrintResponse =
            serde_json::from_str(&serde_json::to_string(&resp).unwrap()).unwrap();
        assert_eq!(back.job_id.as_deref(), Some("job-1"));
        assert!(back.ok);
    }
}
