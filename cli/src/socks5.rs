//! 消费端本地 SOCKS5 服务端握手（RFC 1928 子集，PF v1.3 §6.13 / FR-CONV-12）。
//!
//! 范围：无认证（0x00）+ 仅 CONNECT，目标 IPv4/域名/IPv6 → host:port，由子流 open
//! 信封（target）承载；SOCKS5 reply 码是消费端本地协议态，不产生线上错误段位。

use std::fmt;
use std::time::Duration;

use fabric::{FabricError, FabricNode, Frame, FrameKind, SessionIo};
use futures::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// SOCKS 协议版本（仅 v5）
pub const VER: u8 = 0x05;
/// reply 码（RFC 1928 §6 子集）
pub const REP_OK: u8 = 0x00;
pub const REP_GENERAL: u8 = 0x01;
pub const REP_NOT_ALLOWED: u8 = 0x02;

/// CONNECT 目标地址
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    V4([u8; 4]),
    Domain(String),
    V6([u8; 16]),
}

impl Target {
    /// host:port 字符串（域名原样；IPv6 加 [ ] 以兼容 tokio TcpStream::connect）
    pub fn host_port(&self, port: u16) -> String {
        match self {
            Target::V4(o) => format!("{}.{}.{}.{}:{port}", o[0], o[1], o[2], o[3]),
            Target::Domain(d) => format!("{d}:{port}"),
            Target::V6(o) => {
                let segs: Vec<String> =
                    o.chunks(2).map(|c| format!("{:02x}{:02x}", c[0], c[1])).collect();
                format!("[{}]:{port}", segs.join(":"))
            }
        }
    }
}

/// 本地握手错误（调用方按语义决定回包与断开）
#[derive(Debug)]
pub enum SocksError {
    NotSocks5,
    NoAcceptableMethod,
    BadCommand(u8),
    BadAddress(u8),
    ShortBuffer,
}

impl fmt::Display for SocksError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SocksError::NotSocks5 => write!(f, "非 SOCKS5 客户端"),
            SocksError::NoAcceptableMethod => write!(f, "客户端不支持无认证方式"),
            SocksError::BadCommand(c) => write!(f, "仅支持 CONNECT（收到 CMD={c:#x}）"),
            SocksError::BadAddress(t) => write!(f, "非法地址类型 ATYP={t:#x}"),
            SocksError::ShortBuffer => write!(f, "请求包不完整"),
        }
    }
}

pub fn parse_greeting(buf: &[u8]) -> Result<(), SocksError> {
    // [VER, nmethods, methods...]：仅接受 SOCKS5 且必须支持无认证（0x00）
    let Some(&ver) = buf.first() else {
        return Err(SocksError::ShortBuffer);
    };
    if ver != VER {
        return Err(SocksError::NotSocks5);
    }
    let Some(&n) = buf.get(1) else {
        return Err(SocksError::ShortBuffer);
    };
    if buf.len() < 2 + n as usize {
        return Err(SocksError::ShortBuffer);
    }
    if buf[2..2 + n as usize].contains(&0x00) {
        Ok(())
    } else {
        Err(SocksError::NoAcceptableMethod)
    }
}

/// method 选择应答：ok=true → [05 00]；false → [05 FF]
pub fn method_reply(ok: bool) -> [u8; 2] {
    if ok {
        [VER, 0x00]
    } else {
        // 0xFF：无可接受方式（RFC 1928 §3）
        [VER, 0xFF]
    }
}

/// 解析 CONNECT 请求帧 → (目标, 端口)
pub fn parse_request(buf: &[u8]) -> Result<(Target, u16), SocksError> {
    // [VER, CMD, RSV, ATYP, ADDR..., PORT]；仅 CONNECT（CMD=01）
    if buf.len() < 5 {
        return Err(SocksError::ShortBuffer);
    }
    if buf[0] != VER {
        return Err(SocksError::NotSocks5);
    }
    if buf[1] != 0x01 {
        return Err(SocksError::BadCommand(buf[1]));
    }
    let (target, consumed) = match buf[3] {
        0x01 => {
            if buf.len() < 10 {
                return Err(SocksError::ShortBuffer);
            }
            let mut o = [0u8; 4];
            o.copy_from_slice(&buf[4..8]);
            (Target::V4(o), 4)
        }
        0x03 => {
            let n = buf[4] as usize;
            if buf.len() < 7 + n {
                return Err(SocksError::ShortBuffer);
            }
            let d = std::str::from_utf8(&buf[5..5 + n])
                .map_err(|_| SocksError::BadAddress(3))?
                .to_string();
            (Target::Domain(d), 1 + n)
        }
        0x04 => {
            if buf.len() < 22 {
                return Err(SocksError::ShortBuffer);
            }
            let mut o = [0u8; 16];
            o.copy_from_slice(&buf[4..20]);
            (Target::V6(o), 16)
        }
        t => return Err(SocksError::BadAddress(t)),
    };
    let base = 4 + consumed;
    if buf.len() < base + 2 {
        return Err(SocksError::ShortBuffer);
    }
    let port = u16::from_be_bytes([buf[base], buf[base + 1]]);
    Ok((target, port))
}

/// 终端 reply（10 字节：VER REP RSV ATYP=01 + 0.0.0.0:0 占位）
pub fn reply(rep: u8) -> [u8; 10] {
    // BND.ADDR/BND.PORT 占位 0.0.0.0:0（RFC 1928 §6：CONNECT 成功语义只看 REP）
    [VER, rep, 0x00, 0x01, 0, 0, 0, 0, 0, 0]
}

/// SOCKS 代理管道（PF v1.3 §6.13 / FR-CONV-12）：本地 SOCKS5 握手（无认证 + CONNECT）
/// → 子流 open（target=客户端 CONNECT 目标，准入由对端 Gate 白名单判定）
/// → 按结果回 reply 后双向搬运。
/// 对端 Gate 拒绝 → 05 02（规则拒绝）；其它 open 失败 → 05 01；本地握手失败已按
/// serve_handshake 语义回包，直接断开。
pub async fn pipe(
    node: &FabricNode,
    addr: &str,
    mut sock: tokio::net::TcpStream,
    timeout: Duration,
) -> Result<(), FabricError> {
    // 1) 本地握手：greeting → method 应答 → CONNECT 请求
    let (target, port) = match serve_handshake(&mut sock).await {
        Ok(tp) => tp,
        // 握手失败已按语义回包（如 05 FF），直接断开
        Err(_) => return Ok(()),
    };
    // 2) 子流 open：目标动态决定（对端不产生白名单外出站连接，AC-M2-04）
    let host = target.host_port(port);
    let io = match node.open_tunnel_stream(addr, "socks", &host, timeout).await {
        Ok(io) => io,
        Err(e) => {
            // 对端 Gate 拒绝（close 帧）→ 05 02；拨号/超时等其它失败 → 05 01
            // （FabricError Display 带 "NET-001 对端不可达: " 段位前缀，按子串判定）
            let rep = if e.to_string().contains("对端拒绝") {
                REP_NOT_ALLOWED
            } else {
                REP_GENERAL
            };
            let _ = sock.write_all(&reply(rep)).await;
            return Err(e);
        }
    };
    // 3) open 就绪 → 05 00（BND 占位 0.0.0.0:0，成功语义只看 REP）→ 双向搬运
    let _ = sock.write_all(&reply(REP_OK)).await;
    let SessionIo { mut reader, mut writer } = io;
    let (mut local_r, mut local_w) = sock.into_split();
    // 上行：本地字节 → DATA 帧（payload ≤ 1 MiB 由 Frame::data 保证）
    let up = async move {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match local_r.read(&mut buf).await {
                Ok(0) | Err(_) => {
                    if let Ok(f) = Frame::close("socks upstream end") {
                        let _ = writer.send(f).await;
                    }
                    break;
                }
                Ok(n) => {
                    let Ok(f) = Frame::data(buf[..n].to_vec()) else { break };
                    if writer.send(f).await.is_err() {
                        break;
                    }
                }
            }
        }
    };
    // 下行：DATA 帧 → 本地字节；CLOSE/流结束即断开
    let down = async {
        while let Some(item) = reader.next().await {
            match item {
                Ok(frame) => match frame.kind {
                    FrameKind::Data => {
                        if local_w.write_all(&frame.payload).await.is_err() {
                            break;
                        }
                    }
                    FrameKind::Close => break,
                    _ => {}
                },
                Err(_) => break,
            }
        }
        let _ = local_w.shutdown().await;
    };
    tokio::join!(up, down);
    Ok(())
}

/// 服务端握手全流程：greeting（含 method 应答写出）→ CONNECT 请求。
/// 失败时已按语义回写 reply（greeting 失败回 05 FF），调用方直接断开连接。
pub async fn serve_handshake<T>(sock: &mut T) -> Result<(Target, u16), SocksError>
where
    T: AsyncReadExt + AsyncWriteExt + Unpin,
{
    // greeting：[VER, nmethods, methods...]
    let mut head = [0u8; 2];
    sock.read_exact(&mut head)
        .await
        .map_err(|_| SocksError::ShortBuffer)?;
    let n = head[1] as usize;
    if n == 0 || n > 32 {
        return Err(SocksError::NotSocks5);
    }
    let mut methods = vec![0u8; n];
    sock.read_exact(&mut methods)
        .await
        .map_err(|_| SocksError::ShortBuffer)?;
    let ok = head[0] == VER && methods.contains(&0x00);
    // method 应答：无认证（0x00）或无可用方式（0xFF，客户端应断开）
    let m = method_reply(ok);
    sock.write_all(&m).await.map_err(|_| SocksError::ShortBuffer)?;
    if !ok {
        return Err(SocksError::NoAcceptableMethod);
    }

    // CONNECT 请求：[VER, CMD, RSV, ATYP, ADDR..., PORT]（分读 ATYP 决定剩余长度）
    let mut fixed = [0u8; 5];
    sock.read_exact(&mut fixed)
        .await
        .map_err(|_| SocksError::ShortBuffer)?;
    let extra = match fixed[3] {
        0x01 => 3 + 2,             // IPv4 剩 3 字节（fixed[4] 已含 1）+ 端口 2
        0x03 => fixed[4] as usize + 2, // 域名剩余 DLEN 字节（fixed[4] 为长度字节已读）+ 端口 2
        0x04 => 15 + 2,            // IPv6 剩 15 字节（fixed[4] 已含 1）+ 端口 2
        t => return Err(SocksError::BadAddress(t)),
    };
    let mut rest = vec![0u8; extra];
    sock.read_exact(&mut rest)
        .await
        .map_err(|_| SocksError::ShortBuffer)?;
    let req = [fixed.as_slice(), rest.as_slice()].concat();
    parse_request(&req)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greeting_ok_and_rejects() {
        assert!(parse_greeting(&[5, 1, 0x00]).is_ok());
        assert!(parse_greeting(&[5, 2, 0x00, 0x02]).is_ok());
        assert!(matches!(parse_greeting(&[4, 1, 0]), Err(SocksError::NotSocks5)));
        assert!(matches!(
            parse_greeting(&[5, 1, 0x02]),
            Err(SocksError::NoAcceptableMethod)
        ));
    }

    #[test]
    fn method_reply_bytes() {
        assert_eq!(method_reply(true), [0x05, 0x00]);
        assert_eq!(method_reply(false), [0x05, 0xFF]);
    }

    #[test]
    fn request_ipv4() {
        let buf = [5, 1, 0, 1, 10, 0, 0, 1, 0x1F, 0x90];
        let (t, port) = parse_request(&buf).unwrap();
        assert_eq!(t, Target::V4([10, 0, 0, 1]));
        assert_eq!(port, 8080);
        assert_eq!(t.host_port(port), "10.0.0.1:8080");
    }

    #[test]
    fn request_domain() {
        let mut buf = vec![5, 1, 0, 3, 11];
        buf.extend_from_slice(b"example.com");
        buf.extend_from_slice(&443u16.to_be_bytes());
        let (t, port) = parse_request(&buf).unwrap();
        assert_eq!(t, Target::Domain("example.com".into()));
        assert_eq!(port, 443);
        assert_eq!(t.host_port(port), "example.com:443");
    }

    #[test]
    fn request_ipv6_bracketed() {
        let mut buf = vec![5, 1, 0, 4];
        buf.extend_from_slice(&[0x26, 0x06, 0x2c, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x2c]);
        buf.extend_from_slice(&80u16.to_be_bytes());
        let (t, port) = parse_request(&buf).unwrap();
        assert_eq!(t.host_port(port), "[2606:2c00:0000:0000:0000:0000:0000:002c]:80");
    }

    #[test]
    fn request_rejects_non_connect_and_bad_atyp() {
        let buf = [5, 2, 0, 1, 10, 0, 0, 1, 0, 80];
        assert!(matches!(parse_request(&buf), Err(SocksError::BadCommand(2))));
        let buf = [5, 1, 0, 9, 10, 0, 0, 1, 0, 80];
        assert!(matches!(parse_request(&buf), Err(SocksError::BadAddress(9))));
        assert!(matches!(parse_request(&[5, 1, 0]), Err(SocksError::ShortBuffer)));
    }

    #[test]
    fn reply_bytes_shape() {
        let r = reply(REP_OK);
        assert_eq!(r[0], 5);
        assert_eq!(r[1], REP_OK);
        assert_eq!(r[3], 1);
        assert_eq!(&r[4..10], &[0, 0, 0, 0, 0, 0]);
    }

    #[tokio::test]
    async fn handshake_full_flow() {
        use tokio::io::duplex;
        let (mut client, mut server) = duplex(1024);
        let task = tokio::spawn(async move { serve_handshake(&mut server).await });
        // greeting（无认证）→ method 应答 → CONNECT example.com:443
        client.write_all(&[5, 1, 0]).await.unwrap();
        let mut ack = [0u8; 2];
        client.read_exact(&mut ack).await.unwrap();
        assert_eq!(ack, method_reply(true));
        let mut req = vec![5, 1, 0, 3, 11];
        req.extend_from_slice(b"example.com");
        req.extend_from_slice(&443u16.to_be_bytes());
        client.write_all(&req).await.unwrap();
        let (t, port) = task.await.unwrap().unwrap();
        assert_eq!(t.host_port(port), "example.com:443");
    }

    #[tokio::test]
    async fn handshake_rejects_no_auth_method() {
        use tokio::io::duplex;
        let (mut client, mut server) = duplex(1024);
        let task = tokio::spawn(async move { serve_handshake(&mut server).await });
        client.write_all(&[5, 1, 0x02]).await.unwrap();
        let mut ack = [0u8; 2];
        client.read_exact(&mut ack).await.unwrap();
        assert_eq!(ack, method_reply(false));
        assert!(matches!(task.await.unwrap(), Err(SocksError::NoAcceptableMethod)));
    }
}
