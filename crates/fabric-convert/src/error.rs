//! 基座错误段位（PF v1.2 附录B：NET- 段位为线上契约）

#[derive(Debug, thiserror::Error)]
pub enum FabricError {
    #[error("NET-001 对端不可达: {0}")]
    NetUnreachable(String),
    #[error("NET-002 握手失败: {0}")]
    Handshake(String),
    #[error("NET-003 协议违规断连: {0}")]
    ProtocolViolation(String),
    #[error("NET-004 relay 预留失败: {0}")]
    RelayReservation(String),
    /// TcpForward 错误段位（PF 6.2：TP-001 会话超限 / TP-002 白名单拒绝 / TP-003 目标连接失败）
    #[error("{0}")]
    Tp(String),
    /// UdpSession 错误段位（PF 6.3：UDP-001..；仅出站，禁广播/多播）
    #[error("{0}")]
    Udp(String),
    /// UdsForward 错误段位（PF 6.4：UDS-001..）
    #[error("{0}")]
    Uds(String),
    /// SerialTap 错误段位（PF 6.5：SER-001 设备打开失败 / SER-002 白名单拒绝 / SER-003 设备忙或无权限 / SER-004 波特率非法）
    #[error("{0}")]
    Ser(String),
    /// BlockStream 错误段位（PF 6.7：FS-001 路径越界 / FS-002 校验失败 / FS-003 块序号非法）
    #[error("{0}")]
    Fs(String),
    /// HttpGw 错误段位（PF 6.8：HTTP-001 会话超限 / HTTP-002 ACL 未命中 / HTTP-003 出站目标校验失败）
    /// HTTP-001 复用语义清单（HTTP 会话级错误统一登记）：method 非法、请求构造失败、
    /// 请求体超限（413）、上游失败（502）、上游超时（504）
    #[error("{0}")]
    Http(String),
    /// MqttGw 错误段位（PF 6.9：MQTT-001 连接类 / MQTT-002 主题白名单拒绝 / MQTT-003 QoS 超限）
    #[error("{0}")]
    Mqtt(String),
    /// StreamCast 错误段位（PF 6.12：CAST-001 会话超限 / CAST-002 参数非法 / CAST-003 反馈帧违规 / CAST-004 fan-out 上限）
    #[error("{0}")]
    Cast(String),
    /// SocksProxy 错误段位（PF 6.13 v1.3：SK-001 会话超限 / SK-002 白名单外目标 / SK-003 上游连接失败）
    #[error("{0}")]
    Sk(String),
    /// PrintGw 错误段位（PF v1.5 6.15：PRINT-001 打印机不可见/不存在 / PRINT-002 任务提交失败 /
    /// PRINT-003 信封或参数违规——error 信封语义，会话继续；帧级违规走 NET-003 断连）
    #[error("{0}")]
    Print(String),
    /// UsbTap 错误段位（PF 6.6：USB-001 会话超限 / USB-002 设备不在白名单 / USB-003 参数非法 /
    /// USB-004 设备不可用 / USB-005 接口占用或 claim 失败 / USB-006 传输失败或设备拔出 / USB-007 mass-storage 默认排除）
    #[error("{0}")]
    Usb(String),
    #[error("注册表重名拒绝（FR-CONV-01）: {0}")]
    RegistryDuplicate(String),
    #[error("非法协议名（须以 '/' 开头）: {0}")]
    IllegalProtoName(String),
    #[error("配置错误: {0}")]
    Config(String),
    #[error("帧错误: {0}")]
    Frame(#[from] crate::frame::FrameError),
    #[error("IO: {0}")]
    Io(#[from] std::io::Error),
}
