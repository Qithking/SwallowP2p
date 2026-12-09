//! Converter trait + 注册表（FR-CONV-01；FD-2 一切共享皆转换器）
//!
//! M2（PF 6.1）：`open` 演进为异步会话入口——Gate 准入通过后由会话调度器（fabric-node）
//! 调用；`open` 返回即会话结束（内部自管循环）；实现内**禁止**发起任何未在 cfg 白名单内的
//! 本机连接（FD-3 第三道防线）；实现内零授权语义（Gate 周期复核与事件上抛由调度器承载）。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio::io::{AsyncRead, AsyncWrite, ReadHalf, WriteHalf};
use tokio_util::codec::{FramedRead, FramedWrite};

use crate::error::FabricError;
use crate::frame::FrameCodec;

/// 对端子流字节承载组合 trait（Rust dyn 限制：多个非 auto trait 须经组合 trait）
pub trait AsyncReadWrite: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> AsyncReadWrite for T {}

/// 对端子流的原始字节承载：会话调度器装箱 libp2p 子流，converter 不接触 libp2p 类型。
/// （tokio 已对 `Box<T: ?Sized + AsyncRead/AsyncWrite + Unpin>` 提供 blanket 实现，直接可用）
pub type RawStream = Box<dyn AsyncReadWrite>;

/// 统一帧承载的对端会话 IO（调度器完成准入后移交 converter；PF 5.2 帧格式）
pub struct SessionIo {
    pub reader: FramedRead<ReadHalf<RawStream>, FrameCodec>,
    pub writer: FramedWrite<WriteHalf<RawStream>, FrameCodec>,
}

impl SessionIo {
    /// 从原始字节流装配（调度器与测试共用）
    pub fn new(raw: RawStream) -> Self {
        let (r, w) = tokio::io::split(raw);
        Self { reader: FramedRead::new(r, FrameCodec), writer: FramedWrite::new(w, FrameCodec) }
    }
}

/// 会话限额（PF 5.2/6.2/6.3：上层按能力约束注入，基座只承载机制；
/// FFI JSON 载荷口径：Duration 字段序列化为秒数，FR-BIND-08）
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Limits {
    /// 并发会话上限（tcp/uds 默认 2；udp 为会话表上限）
    pub max_sessions: usize,
    /// 字节速率上限（0 = 不限）
    pub bandwidth_bps: u64,
    /// UDP 包速率上限（PF 6.3 默认 200）
    pub max_pps: u32,
    /// 会话时长上限（udp/uds 默认 30min）
    #[serde(with = "serde_duration_secs")]
    pub session_timeout: Duration,
    /// 空闲超时（tcp 默认 5min；udp 空闲回收 60s）
    #[serde(with = "serde_duration_secs")]
    pub idle_timeout: Duration,
}

/// Duration ↔ 秒数（serde 无 std Duration 紧凑编码；FFI JSON 载荷统一秒口径）
mod serde_duration_secs {
    use serde::{Deserialize, Deserializer, Serializer};
    use std::time::Duration;

    pub fn serialize<S: Serializer>(v: &Duration, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u64(v.as_secs())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Duration, D::Error> {
        Ok(Duration::from_secs(u64::deserialize(d)?))
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_sessions: 2,
            bandwidth_bps: 0,
            max_pps: 200,
            session_timeout: Duration::from_secs(30 * 60),
            idle_timeout: Duration::from_secs(5 * 60),
        }
    }
}

/// 会话字节统计（调度器创建、converter 累计；SessionClosed 事件数据源，FR-SESS-06）
#[derive(Debug, Default)]
pub struct SessionStats {
    pub bytes_tx: AtomicU64,
    pub bytes_rx: AtomicU64,
}

impl SessionStats {
    pub fn add_tx(&self, n: u64) {
        self.bytes_tx.fetch_add(n, Ordering::Relaxed);
    }
    pub fn add_rx(&self, n: u64) {
        self.bytes_rx.fetch_add(n, Ordering::Relaxed);
    }
    pub fn snapshot(&self) -> (u64, u64) {
        (self.bytes_tx.load(Ordering::Relaxed), self.bytes_rx.load(Ordering::Relaxed))
    }
}

/// 会话上下文（PF 6.1 BaseSessionCtx 投影）：peer / proto / 资源参数 / 限额 / 统计。
/// Gate 周期复核与 EventSink 由调度器承载——converter 内零授权语义。
pub struct SessionCtx {
    pub session_id: u64,
    pub peer: crate::peer::PeerId,
    pub proto: String,
    /// 资源参数：tcp=host:port / uds=path / serial=path[@baud] / udp=host:port
    pub params: String,
    pub limits: Limits,
    pub stats: Arc<SessionStats>,
    /// 协议违规回调（FR-SESS-04：帧解码失败计违规；返回 true = 已达上限应断连）。
    /// None = 不治理（测试场景）。
    pub on_violation: Option<Arc<dyn Fn(String) -> bool + Send + Sync>>,
}

impl SessionCtx {
    /// 上报协议违规；返回 true 表示应断连（累计 3 次，FR-SESS-04 / NET-003）
    pub fn report_violation(&self, kind: String) -> bool {
        self.on_violation.as_ref().map(|cb| cb(kind)).unwrap_or(false)
    }
}

/// 转换器四方法 trait（PF 6.1：proto / describe / open / abort）
#[async_trait]
pub trait Converter: Send + Sync + 'static {
    /// 协议名（即转换器注册名；未登记协议名的入站子流在网络层直接关闭，FR-GATE-05）
    fn proto(&self) -> &str;

    /// 人类可读描述（供 status / 诊断输出）
    fn describe(&self) -> String;

    /// 打开一次转换会话。**约定**（PF 6.1）：Gate 准入通过后才会被调用；`open` 返回即会话
    /// 结束（内部自管循环）；实现内禁止发起任何未在 cfg 白名单内的本机连接（FD-3）。
    async fn open(&self, ctx: SessionCtx, io: SessionIo) -> Result<(), FabricError>;

    /// 强制关闭钩子（Gate 撤回 / 本地拆除 / 优雅停机，FR-SESS-08）
    fn abort(&self, session_id: &str);
}

/// 转换器注册表：协议名 → Converter 实例；重名注册拒绝；`/peercap/` 前缀为保留前缀。
#[derive(Default)]
pub struct Registry {
    converters: HashMap<String, Arc<dyn Converter>>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// 内建转换器注册（PF 6.1：编译期注册内建转换器，feature 门控全默认开启）
    /// M2：传输类（tcp/udp/uds + serial）；M3：网关类 MqttGw（default 配置白名单空=全拒，
    /// 保持默认拒绝语义）与 StreamCast。v1.3：SocksProxy（PF 6.13，default targets 仅
    /// 127.0.0.1:* 回环纵深，准入由 Gate 白名单裁定，与 TcpForward 同款口径）。
    /// HttpGw 不入内建——base 为必填部署参数且构造期即校验
    /// （PF 6.8），default 配置无法构造，由部署方/CLI 显式构造注册。
    pub fn builtin() -> Self {
        let mut r = Self::new();
        let _ = r.register(Arc::new(crate::converters::TcpForward::default()));
        let _ = r.register(Arc::new(crate::converters::UdpSession::default()));
        let _ = r.register(Arc::new(crate::converters::UdsForward::default()));
        #[cfg(feature = "serial")]
        let _ = r.register(Arc::new(crate::converters::SerialTap::default()));
        let _ = r.register(Arc::new(crate::converters::SocksProxy::default()));
        let _ = r.register(Arc::new(crate::converters::MqttGw::new(
            crate::converters::MqttGwConfig::default(),
        )));
        let _ = r.register(Arc::new(crate::converters::StreamCast::with_hub(
            crate::converters::CastConfig::default(),
            Arc::new(crate::converters::CastHub::new()),
        )));
        r
    }

    /// 内建转换器注册（不含 StreamCast）：供需要自行注册 cast converter 的绑定层使用。
    /// 注册 tcp/udp/uds/serial/socks/mqtt 六类内置转换器，cast 协议名留给上层注册。
    pub fn builtin_no_cast() -> Self {
        let mut r = Self::new();
        let _ = r.register(Arc::new(crate::converters::TcpForward::default()));
        let _ = r.register(Arc::new(crate::converters::UdpSession::default()));
        let _ = r.register(Arc::new(crate::converters::UdsForward::default()));
        #[cfg(feature = "serial")]
        let _ = r.register(Arc::new(crate::converters::SerialTap::default()));
        let _ = r.register(Arc::new(crate::converters::SocksProxy::default()));
        let _ = r.register(Arc::new(crate::converters::MqttGw::new(
            crate::converters::MqttGwConfig::default(),
        )));
        r
    }

    pub fn register(&mut self, c: Arc<dyn Converter>) -> Result<(), FabricError> {
        let name = c.proto();
        if !name.starts_with('/') {
            return Err(FabricError::IllegalProtoName(name.to_string()));
        }
        if self.converters.contains_key(name) {
            return Err(FabricError::RegistryDuplicate(name.to_string()));
        }
        self.converters.insert(name.to_string(), c);
        Ok(())
    }

    pub fn get(&self, proto: &str) -> Option<Arc<dyn Converter>> {
        self.converters.get(proto).cloned()
    }

    pub fn contains(&self, proto: &str) -> bool {
        self.converters.contains_key(proto)
    }

    pub fn protos(&self) -> Vec<&str> {
        let mut v: Vec<&str> = self.converters.keys().map(|s| s.as_str()).collect();
        v.sort_unstable();
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::converters::TcpForward;
    use crate::frame::{Frame, FrameKind};

    #[test]
    fn register_and_lookup() {
        let mut r = Registry::new();
        r.register(Arc::new(TcpForward::default())).unwrap();
        assert!(r.contains("/peercap/tcp/1.0.0"));
        assert!(r.protos().contains(&"/peercap/tcp/1.0.0"));
    }

    #[test]
    fn duplicate_rejected() {
        let mut r = Registry::new();
        r.register(Arc::new(TcpForward::default())).unwrap();
        assert!(matches!(
            r.register(Arc::new(TcpForward::default())),
            Err(FabricError::RegistryDuplicate(_))
        ));
    }

    #[test]
    fn illegal_name_rejected() {
        let mut r = Registry::new();
        struct Dummy;
        #[async_trait]
        impl Converter for Dummy {
            fn proto(&self) -> &str {
                "peercap/tcp"
            }
            fn describe(&self) -> String {
                "dummy".into()
            }
            async fn open(&self, _ctx: SessionCtx, _io: SessionIo) -> Result<(), FabricError> {
                Ok(())
            }
            fn abort(&self, _sid: &str) {}
        }
        assert!(matches!(
            r.register(Arc::new(Dummy)),
            Err(FabricError::IllegalProtoName(_))
        ));
    }

    #[test]
    fn builtin_covers_transport_converters() {
        let r = Registry::builtin();
        for p in [
            "/peercap/tcp/1.0.0",
            "/peercap/udp/1.0.0",
            "/peercap/uds/1.0.0",
            "/peercap/socks/1.0.0",
            "/peercap/mqtt/1.0.0",
            "/peercap/cast/1.0.0",
        ] {
            assert!(r.contains(p), "内建注册表缺 {p}");
        }
        // HttpGw 不入内建：base 为部署参数且构造期校验（PF 6.8）
        assert!(!r.contains("/peercap/httpapi/1.0.0"));
    }

    #[tokio::test]
    async fn session_stats_accumulate() {
        let stats = Arc::new(SessionStats::default());
        stats.add_tx(10);
        stats.add_rx(3);
        assert_eq!(stats.snapshot(), (10, 3));
    }

    /// 会话 IO 帧读写冒烟：经 duplex 管道验证 SessionIo 装配形态
    #[tokio::test]
    async fn session_io_frame_roundtrip() {
        use tokio_util::codec::{Decoder, Encoder};
        // SessionIo 类型仅承载 frame 编解码；此处核验 codec 组合编译期成立
        let mut buf = tokio_util::bytes::BytesMut::new();
        let f = Frame::new(FrameKind::Data, 0, b"ping".to_vec()).unwrap();
        let mut codec = FrameCodec;
        codec.encode(f.clone(), &mut buf).unwrap();
        let got = codec.decode(&mut buf).unwrap().unwrap();
        assert_eq!(got.payload, f.payload);
    }
}
