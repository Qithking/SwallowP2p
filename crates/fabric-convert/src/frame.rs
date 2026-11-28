//! 统一帧格式（FR-SESS-02；权威定义 PF v1.2 附录B）
//!
//! `Frame { len: u32 LE (≤1 MiB), kind: u8, flags: u8, payload }`
//! kind：0x01 DATA | 0x02 CLOSE | 0x03 ACK | 0x04 PING | 0x05 META
//! flags：0x01 EOM | 0x02 URGENT（URGENT 保留给控制类帧优先投递）

use bytes::{BufMut, Bytes, BytesMut};

/// payload 上限 1 MiB（PF 附录B）
pub const MAX_PAYLOAD_BYTES: usize = 1024 * 1024;
/// 帧头长度：len(4) + kind(1) + flags(1)
pub const HEADER_LEN: usize = 6;

pub const FLAG_EOM: u8 = 0x01;
pub const FLAG_URGENT: u8 = 0x02;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    Data,
    Close,
    Ack,
    Ping,
    Meta,
}

impl FrameKind {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0x01 => Some(Self::Data),
            0x02 => Some(Self::Close),
            0x03 => Some(Self::Ack),
            0x04 => Some(Self::Ping),
            0x05 => Some(Self::Meta),
            _ => None,
        }
    }

    pub fn to_u8(self) -> u8 {
        match self {
            Self::Data => 0x01,
            Self::Close => 0x02,
            Self::Ack => 0x03,
            Self::Ping => 0x04,
            Self::Meta => 0x05,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub kind: FrameKind,
    pub flags: u8,
    pub payload: Bytes,
}

#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    #[error("帧超长: {0} B > {MAX_PAYLOAD_BYTES} B（PF 附录B）")]
    Oversize(usize),
    #[error("非法帧类型: 0x{0:02x}")]
    IllegalKind(u8),
    #[error("非法帧标志: 0x{0:02x}")]
    IllegalFlags(u8),
    /// IO 层错误（FrameCodec 承载于 tokio-codec 时所需）
    #[error("IO: {0}")]
    Io(#[from] std::io::Error),
}

impl Frame {
    pub fn new(kind: FrameKind, flags: u8, payload: impl Into<Bytes>) -> Result<Self, FrameError> {
        let payload = payload.into();
        if payload.len() > MAX_PAYLOAD_BYTES {
            return Err(FrameError::Oversize(payload.len()));
        }
        if flags & !(FLAG_EOM | FLAG_URGENT) != 0 {
            return Err(FrameError::IllegalFlags(flags));
        }
        Ok(Self { kind, flags, payload })
    }

    pub fn data(payload: impl Into<Bytes>) -> Result<Self, FrameError> {
        Self::new(FrameKind::Data, 0, payload)
    }

    pub fn close(reason: impl AsRef<[u8]>) -> Result<Self, FrameError> {
        Self::new(FrameKind::Close, FLAG_EOM, reason.as_ref().to_vec())
    }

    pub fn is_eom(&self) -> bool {
        self.flags & FLAG_EOM != 0
    }

    pub fn is_urgent(&self) -> bool {
        self.flags & FLAG_URGENT != 0
    }

    /// 编码到缓冲（len u32 LE + kind + flags + payload）
    pub fn encode(&self, dst: &mut BytesMut) {
        dst.reserve(HEADER_LEN + self.payload.len());
        dst.put_u32_le(self.payload.len() as u32);
        dst.put_u8(self.kind.to_u8());
        dst.put_u8(self.flags);
        dst.put_slice(&self.payload);
    }

    /// 从缓冲解码一帧；数据不足返回 `Ok(None)`（等待更多输入）。
    /// 超长 / 非法 kind / 非法 flags 计协议违规（交由调用方进入违规治理，FR-SESS-04）。
    pub fn decode(src: &mut BytesMut) -> Result<Option<Self>, FrameError> {
        if src.len() < HEADER_LEN {
            return Ok(None);
        }
        let len = u32::from_le_bytes([src[0], src[1], src[2], src[3]]) as usize;
        if len > MAX_PAYLOAD_BYTES {
            return Err(FrameError::Oversize(len));
        }
        let kind = FrameKind::from_u8(src[4]).ok_or(FrameError::IllegalKind(src[4]))?;
        let flags = src[5];
        if flags & !(FLAG_EOM | FLAG_URGENT) != 0 {
            return Err(FrameError::IllegalFlags(flags));
        }
        if src.len() < HEADER_LEN + len {
            src.reserve(HEADER_LEN + len - src.len());
            return Ok(None);
        }
        let _header = src.split_to(HEADER_LEN);
        let payload = src.split_to(len).freeze();
        Ok(Some(Self { kind, flags, payload }))
    }
}

/// 帧编解码器（PF v1.2 8.3：`pub struct FrameCodec`——上层可直接复用），
/// 供 tokio-codec FramedRead/FramedWrite 承载统一帧；解码错误即协议违规（交调用方治理）。
#[derive(Debug, Default, Clone, Copy)]
pub struct FrameCodec;

impl tokio_util::codec::Decoder for FrameCodec {
    type Item = Frame;
    type Error = FrameError;

    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<Self::Item>, Self::Error> {
        Frame::decode(src)
    }
}

impl tokio_util::codec::Encoder<Frame> for FrameCodec {
    type Error = FrameError;

    fn encode(&mut self, item: Frame, dst: &mut BytesMut) -> Result<(), Self::Error> {
        item.encode(dst);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Buf;

    #[test]
    fn roundtrip() {
        let f = Frame::data(b"hello echo".to_vec()).unwrap();
        let mut buf = BytesMut::new();
        f.encode(&mut buf);
        let got = Frame::decode(&mut buf).unwrap().unwrap();
        assert_eq!(got, f);
        assert_eq!(buf.remaining(), 0);
    }

    #[test]
    fn partial_then_complete() {
        let f = Frame::data(vec![7u8; 100]).unwrap();
        let mut buf = BytesMut::new();
        f.encode(&mut buf);
        let mut half = buf.split_to(8);
        assert!(Frame::decode(&mut half).unwrap().is_none());
        half.unsplit(buf);
        assert_eq!(Frame::decode(&mut half).unwrap().unwrap(), f);
    }

    #[test]
    fn oversize_is_violation() {
        let mut buf = BytesMut::new();
        buf.put_u32_le((MAX_PAYLOAD_BYTES + 1) as u32);
        buf.put_u8(0x01);
        buf.put_u8(0x00);
        assert!(matches!(Frame::decode(&mut buf), Err(FrameError::Oversize(_))));
    }

    #[test]
    fn illegal_kind_is_violation() {
        let mut buf = BytesMut::new();
        buf.put_u32_le(0);
        buf.put_u8(0x7f);
        buf.put_u8(0x00);
        assert!(matches!(Frame::decode(&mut buf), Err(FrameError::IllegalKind(_))));
    }
}
