//! UsbTap —— USB 接口透传（PF v1.2 §6.6 / FR-CONV-06，协议名 /peercap/usb/1.0.0）
//!
//! 流程（PF 6.6）：nusb 枚举 VID:PID → 打开设备 → claim 指定 interface（互斥：同一接口
//! 同一时刻至多一个会话，内存 Mutex + 本地标记）→ 控制 / 批量传输按 op 透传。
//!
//! op 帧契约（DATA 帧承载，请求 12B 头 / 响应 8B 头）：
//! - 请求 `[op u8][ep u8][request u8][ctrl_type u8][value u16 LE][index u16 LE][len u32 LE] + payload`
//!   op：1=bulk_out（payload=len 字节）/ 2=bulk_in（len=期望读长 ≤64KiB，payload 空）/
//!   3=control_out / 4=control_in；control 传输时 ep 字节承载 recipient（0=Device
//!   1=Interface 2=Endpoint 3=Other），ctrl_type：0=Standard 1=Class 2=Vendor。
//! - 响应 `[op echo u8][status u8][rsv u8][rsv u8][len u32 LE] + payload`；
//!   status 0=ok 1=失败；IN 传输 payload=实际读到的数据。
//!
//! 安全（PF 6.6）：默认排除 mass-storage 类设备（设备级或任一接口 class=0x08，防整盘暴露）；
//! 白名单核对 vid:pid（FD-3）。拔出即关并上抛事件：传输 Disconnected/Fault → 会话结束 +
//! [`UsbEvent::Detached`]；`start_watch()` 启动 nusb 热插拔监视，拔出主动触发该设备全部会话 abort。
//!
//! 错误段位：USB-001 会话超限 / USB-002 设备不在白名单 / USB-003 设备参数或 op 帧非法 /
//! USB-004 设备不可用（未找到/打开失败/watch 启动失败）/ USB-005 接口占用或 claim 失败 /
//! USB-006 传输失败（拔出或故障）/ USB-007 mass-storage 默认排除。
//!
//! 注册口径：不进 Registry::builtin()（feature 默认关闭 + 硬件语义），部署方开启
//! `usb` feature 后显式注册（与 HttpGw/MqttGw 同口径）。

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use async_trait::async_trait;
use futures::{SinkExt, StreamExt};
use nusb::DeviceId;
use nusb::transfer::{ControlIn, ControlOut, RequestBuffer, TransferError};
use tokio::sync::broadcast;

use super::{
    AbortMap, AbortSignal, SessionGuard, abort_register, abort_trigger, abort_unregister,
    whitelist_allows, whitelist_error,
};
use crate::converter::{Converter, SessionCtx, SessionIo};
use crate::error::FabricError;
use crate::frame::{Frame, FrameKind};

/// 请求帧头长度：op/ep/request/ctrl_type/value/index/len
pub const USB_REQ_HEADER_LEN: usize = 12;
/// 响应帧头长度：op/status/rsv/rsv/len
pub const USB_RESP_HEADER_LEN: usize = 8;

pub const OP_BULK_OUT: u8 = 1;
pub const OP_BULK_IN: u8 = 2;
pub const OP_CONTROL_OUT: u8 = 3;
pub const OP_CONTROL_IN: u8 = 4;

/// 单次 IN 期望读长度上限（nusb wLength 上限 u16，64KiB 防对端占内存）
pub const MAX_IN_LEN: usize = 64 * 1024;
/// mass-storage 类码（USB 规范 bDeviceClass/bInterfaceClass）
pub const CLASS_MASS_STORAGE: u8 = 0x08;

/// 对端 op 传输请求（PF 6.6 控制 / 批量透传的最小操作集）
#[derive(Debug, Clone, PartialEq)]
pub enum UsbRequest {
    /// 批量出：向 endpoint 写 data
    BulkOut { endpoint: u8, data: Vec<u8> },
    /// 批量入：从 endpoint 读 length 字节（≤64KiB）
    BulkIn { endpoint: u8, length: usize },
    /// 控制出（recipient 编码在 ep 字节）
    ControlOut {
        control_type: u8,
        recipient: u8,
        request: u8,
        value: u16,
        index: u16,
        data: Vec<u8>,
    },
    /// 控制入（recipient 编码在 ep 字节；length ≤ u16::MAX）
    ControlIn {
        control_type: u8,
        recipient: u8,
        request: u8,
        value: u16,
        index: u16,
        length: usize,
    },
}

impl UsbRequest {
    pub fn op_code(&self) -> u8 {
        match self {
            Self::BulkOut { .. } => OP_BULK_OUT,
            Self::BulkIn { .. } => OP_BULK_IN,
            Self::ControlOut { .. } => OP_CONTROL_OUT,
            Self::ControlIn { .. } => OP_CONTROL_IN,
        }
    }

    /// DATA 帧载荷编码（12B 头 + payload）
    pub fn encode(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(USB_REQ_HEADER_LEN + 8);
        match self {
            Self::BulkOut { endpoint, data } => {
                b.extend_from_slice(&[OP_BULK_OUT, *endpoint, 0, 0]);
                b.extend_from_slice(&[0u8; 4]);
                b.extend_from_slice(&(data.len() as u32).to_le_bytes());
                b.extend_from_slice(data);
            }
            Self::BulkIn { endpoint, length } => {
                b.extend_from_slice(&[OP_BULK_IN, *endpoint, 0, 0]);
                b.extend_from_slice(&[0u8; 4]);
                b.extend_from_slice(&(*length as u32).to_le_bytes());
            }
            Self::ControlOut { control_type, recipient, request, value, index, data } => {
                b.extend_from_slice(&[OP_CONTROL_OUT, *recipient, *request, *control_type]);
                b.extend_from_slice(&value.to_le_bytes());
                b.extend_from_slice(&index.to_le_bytes());
                b.extend_from_slice(&(data.len() as u32).to_le_bytes());
                b.extend_from_slice(data);
            }
            Self::ControlIn { control_type, recipient, request, value, index, length } => {
                b.extend_from_slice(&[OP_CONTROL_IN, *recipient, *request, *control_type]);
                b.extend_from_slice(&value.to_le_bytes());
                b.extend_from_slice(&index.to_le_bytes());
                b.extend_from_slice(&(*length as u32).to_le_bytes());
            }
        }
        b
    }

    /// DATA 帧载荷解析；非法载荷即协议违规（USB-003）
    pub fn decode(payload: &[u8]) -> Result<Self, String> {
        if payload.len() < USB_REQ_HEADER_LEN {
            return Err(format!("op 帧头不足 {USB_REQ_HEADER_LEN}B"));
        }
        let op = payload[0];
        let ep = payload[1];
        let request = payload[2];
        let ct = payload[3];
        let value = u16::from_le_bytes(payload[4..6].try_into().expect("6B"));
        let index = u16::from_le_bytes(payload[6..8].try_into().expect("8B"));
        let len = u32::from_le_bytes(payload[8..12].try_into().expect("12B")) as usize;
        let data = &payload[USB_REQ_HEADER_LEN..];
        match op {
            OP_BULK_OUT => {
                if data.len() != len {
                    return Err("bulk_out payload 长度与 len 不符".into());
                }
                Ok(Self::BulkOut { endpoint: ep, data: data.to_vec() })
            }
            OP_BULK_IN => {
                if !data.is_empty() {
                    return Err("bulk_in 不应携带 payload".into());
                }
                if len > MAX_IN_LEN {
                    return Err(format!("bulk_in 读长 {len} 超上限 {MAX_IN_LEN}"));
                }
                Ok(Self::BulkIn { endpoint: ep, length: len })
            }
            OP_CONTROL_OUT => {
                if ct > 2 {
                    return Err(format!("control_type 非法: {ct}"));
                }
                if ep > 3 {
                    return Err(format!("recipient 非法: {ep}"));
                }
                if data.len() != len {
                    return Err("control_out payload 长度与 len 不符".into());
                }
                Ok(Self::ControlOut {
                    control_type: ct,
                    recipient: ep,
                    request,
                    value,
                    index,
                    data: data.to_vec(),
                })
            }
            OP_CONTROL_IN => {
                if ct > 2 {
                    return Err(format!("control_type 非法: {ct}"));
                }
                if ep > 3 {
                    return Err(format!("recipient 非法: {ep}"));
                }
                if len > u16::MAX as usize || len > MAX_IN_LEN {
                    return Err(format!("control_in 读长 {len} 超上限"));
                }
                Ok(Self::ControlIn {
                    control_type: ct,
                    recipient: ep,
                    request,
                    value,
                    index,
                    length: len,
                })
            }
            _ => Err(format!("op 不识别: {op}")),
        }
    }
}

/// 响应帧载荷编码（8B 头 + payload；status 0=ok 1=失败）
pub fn encode_response(op: u8, status: u8, data: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(USB_RESP_HEADER_LEN + data.len());
    b.push(op);
    b.push(status);
    b.push(0);
    b.push(0);
    b.extend_from_slice(&(data.len() as u32).to_le_bytes());
    b.extend_from_slice(data);
    b
}

/// 响应帧载荷解析（返回 op / status / data；供对端与测试工具参照）
pub fn decode_response(b: &[u8]) -> Result<(u8, u8, Vec<u8>), String> {
    if b.len() < USB_RESP_HEADER_LEN {
        return Err(format!("响应帧头不足 {USB_RESP_HEADER_LEN}B"));
    }
    let len = u32::from_le_bytes(b[4..8].try_into().expect("8B")) as usize;
    let data = &b[USB_RESP_HEADER_LEN..];
    if data.len() != len {
        return Err(format!("响应长度不符: 头 {len} 实际 {}", data.len()));
    }
    Ok((b[0], b[1], data.to_vec()))
}

/// 拔出 / 故障事件（PF 6.6：拔出即会话关闭并上抛事件）
#[derive(Debug, Clone)]
pub enum UsbEvent {
    /// 设备拔出或故障，会话已关闭；key = "vid:pid"（watch 触发）或 "vid:pid#iface"（会话内触发）
    Detached { key: String, session_id: u64 },
}

#[derive(Debug, Clone)]
pub struct UsbTapConfig {
    /// VID:PID 白名单（"vid:pid" hex；'*' 单段通配，语义与 allow.toml 一致）；空 = 全拒
    pub devices: Vec<String>,
    /// 默认排除 mass-storage 类设备（PF 6.6 防整盘暴露）
    pub exclude_mass_storage: bool,
    pub limits: crate::converter::Limits,
}

impl Default for UsbTapConfig {
    fn default() -> Self {
        Self {
            devices: Vec::new(),
            exclude_mass_storage: true,
            limits: Default::default(),
        }
    }
}

pub struct UsbTap {
    cfg: UsbTapConfig,
    aborts: Arc<AbortMap>,
    active: Arc<AtomicUsize>,
    /// 接口互斥（PF 6.6 内存 Mutex + 本地标记）：key="vid:pid#iface" → 占用会话 id
    claimed: Arc<std::sync::Mutex<HashMap<String, u64>>>,
    events: broadcast::Sender<UsbEvent>,
}

impl UsbTap {
    pub fn new(cfg: UsbTapConfig) -> Self {
        Self {
            cfg,
            aborts: Arc::new(Default::default()),
            active: Arc::new(AtomicUsize::new(0)),
            claimed: Arc::new(std::sync::Mutex::new(HashMap::new())),
            events: broadcast::channel(16).0,
        }
    }

    /// 订阅拔出 / 故障事件
    pub fn subscribe(&self) -> broadcast::Receiver<UsbEvent> {
        self.events.subscribe()
    }

    /// 启动热插拔监视（PF 6.6：拔出即会话关闭并上抛事件）；重复调用无害（各 watch 独立）。
    pub fn start_watch(&self) -> Result<(), FabricError> {
        let watch = nusb::watch_devices()
            .map_err(|e| FabricError::Usb(format!("USB-004 热插拔监视启动失败: {e}")))?;
        let claimed = self.claimed.clone();
        let aborts = self.aborts.clone();
        let events = self.events.clone();
        tokio::spawn(async move {
            let mut watch = watch;
            // DeviceId → "vid:pid"（Disconnected 事件只带 DeviceId，需映射回 key）
            let mut known: HashMap<DeviceId, String> = HashMap::new();
            while let Some(ev) = watch.next().await {
                match ev {
                    nusb::hotplug::HotplugEvent::Connected(info) => {
                        known.insert(info.id(), device_key(info.vendor_id(), info.product_id()));
                    }
                    nusb::hotplug::HotplugEvent::Disconnected(id) => {
                        if let Some(dev_key) = known.remove(&id) {
                            detach_sessions(&claimed, &dev_key, &events, &aborts);
                        }
                    }
                }
            }
        });
        Ok(())
    }
}

/// 设备 key："vid:pid"（4 位 hex 小写）
fn device_key(vid: u16, pid: u16) -> String {
    format!("{vid:04x}:{pid:04x}")
}

/// 接口 key："vid:pid#iface"（互斥粒度 = 单个接口）
fn claim_key(vid: u16, pid: u16, iface: u8) -> String {
    format!("{vid:04x}:{pid:04x}#{iface}")
}

/// 设备拔出：触发该设备全部接口会话 abort 并上抛事件（watch 侧；PF 6.6 拔出即关）
fn detach_sessions(
    claimed: &Arc<std::sync::Mutex<HashMap<String, u64>>>,
    dev_key: &str,
    events: &broadcast::Sender<UsbEvent>,
    aborts: &AbortMap,
) {
    let sessions: Vec<u64> = claimed
        .lock()
        .expect("poisoned")
        .iter()
        .filter(|(k, _)| k.starts_with(&format!("{dev_key}#")))
        .map(|(_, sid)| *sid)
        .collect();
    for sid in sessions {
        abort_trigger(aborts, &sid.to_string());
        let _ = events.send(UsbEvent::Detached { key: dev_key.to_string(), session_id: sid });
    }
}

/// 接口互斥登记（USB-005；同一接口同一时刻至多一个会话）
fn try_claim(
    claimed: &std::sync::Mutex<HashMap<String, u64>>,
    key: &str,
    sid: u64,
) -> Result<(), FabricError> {
    let mut m = claimed.lock().expect("poisoned");
    if m.contains_key(key) {
        return Err(FabricError::Usb(format!("USB-005 接口已被占用（同接口互斥）: {key}")));
    }
    m.insert(key.to_string(), sid);
    Ok(())
}

/// 接口互斥释放（仅当占用者是自己，防误删）
fn release_claim(
    claimed: &std::sync::Mutex<HashMap<String, u64>>,
    key: &str,
    sid: u64,
) {
    let mut m = claimed.lock().expect("poisoned");
    if m.get(key) == Some(&sid) {
        m.remove(key);
    }
}

/// 解析 open target："vid:pid@interface"（USB-003）
pub(crate) fn parse_params(params: &str) -> Result<(u16, u16, u8), FabricError> {
    let err = || FabricError::Usb(format!("USB-003 设备参数非法（应为 vid:pid@interface）: {params}"));
    let (dev, iface) = params.rsplit_once('@').ok_or_else(err)?;
    let (vid_s, pid_s) = dev.split_once(':').ok_or_else(err)?;
    let vid = u16::from_str_radix(vid_s.trim_start_matches("0x"), 16).map_err(|_| err())?;
    let pid = u16::from_str_radix(pid_s.trim_start_matches("0x"), 16).map_err(|_| err())?;
    let iface: u8 = iface.parse().map_err(|_| err())?;
    Ok((vid, pid, iface))
}

/// mass-storage 判定（PF 6.6 默认排除防整盘暴露）：设备级或任一接口 class = 0x08
pub(crate) fn is_mass_storage(dev_class: u8, iface_classes: &[u8]) -> bool {
    dev_class == CLASS_MASS_STORAGE || iface_classes.contains(&CLASS_MASS_STORAGE)
}

fn ctrl_type(v: u8) -> nusb::transfer::ControlType {
    // decode 已校验 0..=2
    match v {
        0 => nusb::transfer::ControlType::Standard,
        1 => nusb::transfer::ControlType::Class,
        _ => nusb::transfer::ControlType::Vendor,
    }
}

fn recipient_of(v: u8) -> nusb::transfer::Recipient {
    // decode 已校验 0..=3
    match v {
        0 => nusb::transfer::Recipient::Device,
        1 => nusb::transfer::Recipient::Interface,
        2 => nusb::transfer::Recipient::Endpoint,
        _ => nusb::transfer::Recipient::Other,
    }
}

/// 违规处置（FR-SESS-04）：on_violation None（测试场景）= 断连
fn violation_disconnect(ctx: &SessionCtx, msg: &str) -> bool {
    ctx.on_violation.as_ref().map(|cb| cb(msg.to_string())).unwrap_or(true)
}

#[async_trait]
impl Converter for UsbTap {
    fn proto(&self) -> &str {
        "/peercap/usb/1.0.0"
    }

    fn describe(&self) -> String {
        format!(
            "UsbTap devices={:?} exclude_mass_storage={}（PF 6.6 USB 透传）",
            self.cfg.devices, self.cfg.exclude_mass_storage
        )
    }

    async fn open(&self, ctx: SessionCtx, io: SessionIo) -> Result<(), FabricError> {
        // 1. 参数（USB-003）→ 2. 白名单（USB-002 / FD-3）→ 3. 会话上限（USB-001）
        let (vid, pid, iface_no) = parse_params(&ctx.params)?;
        let dev_key = device_key(vid, pid);
        if !whitelist_allows(&self.cfg.devices, &dev_key) {
            return Err(whitelist_error("USB", &dev_key));
        }
        let _guard = SessionGuard::acquire(&self.active, self.cfg.limits.max_sessions, "USB")?;
        let key = claim_key(vid, pid, iface_no);

        // 4. 枚举 VID:PID（PF 6.6）；未找到 → USB-004
        let info = nusb::list_devices()
            .map_err(|e| FabricError::Usb(format!("USB-004 设备枚举失败: {e}")))?
            .find(|d| d.vendor_id() == vid && d.product_id() == pid)
            .ok_or_else(|| FabricError::Usb(format!("USB-004 设备未找到: {key}")))?;

        // 5. mass-storage 默认排除（PF 6.6 防整盘暴露）→ USB-007
        if self.cfg.exclude_mass_storage {
            let ifaces: Vec<u8> = info.interfaces().map(|i| i.class()).collect();
            if is_mass_storage(info.class(), &ifaces) {
                return Err(FabricError::Usb(format!(
                    "USB-007 mass-storage 类默认排除（防整盘暴露）: {key}"
                )));
            }
        }

        // 6. 打开设备（USB-004）→ 接口互斥登记（USB-005）→ claim interface（USB-005）
        let device = info
            .open()
            .map_err(|e| FabricError::Usb(format!("USB-004 设备打开失败 {key}: {e}")))?;
        try_claim(&self.claimed, &key, ctx.session_id)?;
        let iface = match device.claim_interface(iface_no) {
            Ok(i) => i,
            Err(e) => {
                release_claim(&self.claimed, &key, ctx.session_id);
                return Err(FabricError::Usb(format!("USB-005 claim 接口失败 {key}: {e}")));
            }
        };

        // 7. 会话循环；退出统一释放互斥标记与中止登记
        let abort = abort_register(&self.aborts, &ctx.session_id.to_string());
        let r = run_session(&ctx, io, iface, &abort, &key, &self.events).await;
        abort_unregister(&self.aborts, &ctx.session_id.to_string());
        release_claim(&self.claimed, &key, ctx.session_id);
        r
    }

    fn abort(&self, session_id: &str) {
        abort_trigger(&self.aborts, session_id);
    }
}

/// 会话主循环：对端 DATA op 帧 → 控制 / 批量传输 → 响应帧（PF 6.6 按 op 透传）
async fn run_session(
    ctx: &SessionCtx,
    io: SessionIo,
    iface: nusb::Interface,
    abort: &AbortSignal,
    key: &str,
    events: &broadcast::Sender<UsbEvent>,
) -> Result<(), FabricError> {
    let SessionIo { mut reader, mut writer } = io;
    let idle = ctx.limits.idle_timeout;
    // 会话时长上限（session_timeout）—— deadline 只在主 select 中检查
    let deadline = tokio::time::Instant::now() + ctx.limits.session_timeout;

    loop {
        let frame = tokio::select! {
            _ = abort.notified() => return Ok(()),
            _ = tokio::time::sleep_until(deadline) => return Ok(()),
            item = tokio::time::timeout(idle, reader.next()) => match item {
                Err(_) => return Ok(()), // 空闲超时（PF 6.6 承袭 6.1 空闲语义）
                Ok(None) => return Ok(()), // 对端关闭
                Ok(Some(Err(e))) => { // 帧解码失败计协议违规（FR-SESS-04）
                    if violation_disconnect(ctx, &e.to_string()) {
                        return Err(FabricError::ProtocolViolation(e.to_string()));
                    }
                    continue;
                }
                Ok(Some(Ok(f))) => f,
            }
        };

        if frame.kind == FrameKind::Close {
            return Ok(());
        }
        if frame.kind != FrameKind::Data {
            continue; // Ping/ACK/META 不影响 op 序
        }

        // op 帧解析（USB-003 违规帧：上报后按处置策略继续或断连）
        let req = match UsbRequest::decode(&frame.payload) {
            Ok(r) => r,
            Err(e) => {
                if violation_disconnect(ctx, &e) {
                    return Err(FabricError::Usb(format!("USB-003 {e}")));
                }
                let _ = writer
                    .send(Frame::data(encode_response(0, 1, &[])).expect("≤1MiB"))
                    .await;
                continue;
            }
        };
        let op = req.op_code();

        // 执行传输（idle 超时取消挂死传输：timeout drop → TransferFuture cancel）
        let exec = async {
            match req {
                UsbRequest::BulkOut { endpoint, data } => {
                    iface.bulk_out(endpoint, data).await.into_result().map(|_| Vec::new())
                }
                UsbRequest::BulkIn { endpoint, length } => {
                    iface.bulk_in(endpoint, RequestBuffer::new(length)).await.into_result()
                }
                UsbRequest::ControlOut { control_type, recipient, request, value, index, data } => {
                    let co = ControlOut {
                        control_type: ctrl_type(control_type),
                        recipient: recipient_of(recipient),
                        request,
                        value,
                        index,
                        data: &data,
                    };
                    iface.control_out(co).await.into_result().map(|_| Vec::new())
                }
                UsbRequest::ControlIn { control_type, recipient, request, value, index, length } => {
                    let ci = ControlIn {
                        control_type: ctrl_type(control_type),
                        recipient: recipient_of(recipient),
                        request,
                        value,
                        index,
                        length: length as u16,
                    };
                    iface.control_in(ci).await.into_result()
                }
            }
        };
        let resp = match tokio::time::timeout(idle, exec).await {
            Err(_) => encode_response(op, 1, &[]), // 传输超时（Cancelled 同路）：status=1 继续
            Ok(Ok(data)) => encode_response(op, 0, &data),
            Ok(Err(TransferError::Stall)) => encode_response(op, 1, &[]), // STALL 可恢复，会话继续
            Ok(Err(te)) => {
                // 拔出 / 故障：PF 6.6 拔出即会话关闭并上抛事件
                let _ = events.send(UsbEvent::Detached { key: key.to_string(), session_id: ctx.session_id });
                let _ = writer
                    .send(Frame::data(encode_response(op, 1, &[])).expect("≤1MiB"))
                    .await;
                return Err(FabricError::Usb(format!("USB-006 传输失败（设备拔出或故障）: {te}")));
            }
        };
        if writer.send(Frame::data(resp).expect("≤1MiB")).await.is_err() {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- 参数解析（USB-003）----
    #[test]
    fn parse_params_ok() {
        assert_eq!(parse_params("1a86:7523@0").unwrap(), (0x1a86, 0x7523, 0));
        assert_eq!(parse_params("046D:C52B@2").unwrap(), (0x046d, 0xc52b, 2));
        assert_eq!(parse_params("0x1234:0xabcd@255").unwrap(), (0x1234, 0xabcd, 255));
    }

    #[test]
    fn parse_params_err() {
        for s in ["", "1a86:7523", "1a86@0", "zz:11@0", "1a86:zz@0", "1a86:7523@x", "1a86:7523@300"] {
            let e = parse_params(s).unwrap_err().to_string();
            assert!(e.contains("USB-003"), "{s} → {e}");
        }
    }

    // ---- mass-storage 排除（USB-007 / PF 6.6）----
    #[test]
    fn mass_storage_detection() {
        assert!(is_mass_storage(0x08, &[])); // 设备级
        assert!(is_mass_storage(0x00, &[0x03, 0x08])); // 接口级
        assert!(!is_mass_storage(0x00, &[0x03, 0x02])); // HID / CDC 不受影响
    }

    // ---- op 帧编解码 ----
    #[test]
    fn request_roundtrip() {
        let reqs = vec![
            UsbRequest::BulkOut { endpoint: 1, data: b"hello".to_vec() },
            UsbRequest::BulkIn { endpoint: 0x81, length: 512 },
            UsbRequest::ControlOut { control_type: 2, recipient: 1, request: 0x07, value: 0x11, index: 0, data: vec![1, 2, 3] },
            UsbRequest::ControlIn { control_type: 0, recipient: 0, request: 0x06, value: 0x0100, index: 0, length: 64 },
        ];
        for req in reqs {
            let enc = req.encode();
            assert_eq!(enc[0], req.op_code());
            assert_eq!(UsbRequest::decode(&enc).unwrap(), req);
        }
    }

    #[test]
    fn request_decode_invalid() {
        // 头不足 / op 不识别 / OUT 长度不符 / IN 超上限 / control 字段非法
        let mut short = vec![OP_BULK_OUT, 1, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0];
        short.pop();
        assert!(UsbRequest::decode(&short).is_err());
        assert!(UsbRequest::decode(&[9u8; USB_REQ_HEADER_LEN]).is_err());
        let mut bad_out = UsbRequest::BulkOut { endpoint: 1, data: vec![1, 2] }.encode();
        bad_out[8] = 3; // len 改为 3，payload 只有 2
        assert!(UsbRequest::decode(&bad_out).is_err());
        let bad_in = UsbRequest::BulkIn { endpoint: 1, length: MAX_IN_LEN + 1 }.encode();
        assert!(UsbRequest::decode(&bad_in).is_err());
        let mut bad_ct = UsbRequest::ControlIn { control_type: 9, recipient: 0, request: 0, value: 0, index: 0, length: 8 }.encode();
        bad_ct[3] = 9;
        assert!(UsbRequest::decode(&bad_ct).is_err());
        let mut bad_rc = UsbRequest::ControlOut { control_type: 0, recipient: 0, request: 0, value: 0, index: 0, data: vec![] }.encode();
        bad_rc[1] = 7;
        assert!(UsbRequest::decode(&bad_rc).is_err());
    }

    #[test]
    fn response_roundtrip() {
        let enc = encode_response(OP_BULK_IN, 0, b"abc");
        assert_eq!(decode_response(&enc).unwrap(), (OP_BULK_IN, 0, b"abc".to_vec()));
        assert_eq!(decode_response(&encode_response(OP_BULK_OUT, 1, &[])).unwrap().1, 1);
        assert!(decode_response(&[0u8; 4]).is_err());
        let mut bad = encode_response(OP_BULK_IN, 0, b"abc");
        bad[4] = 9;
        assert!(decode_response(&bad).is_err());
    }

    // ---- 接口互斥（USB-005；PF 6.6 内存 Mutex + 本地标记）----
    #[test]
    fn claim_mutex() {
        let m = std::sync::Mutex::new(HashMap::new());
        try_claim(&m, "1a86:7523#0", 1).unwrap();
        let e = try_claim(&m, "1a86:7523#0", 2).unwrap_err().to_string();
        assert!(e.contains("USB-005"), "{e}");
        // 其它接口不受影响
        try_claim(&m, "1a86:7523#1", 2).unwrap();
        release_claim(&m, "1a86:7523#0", 2); // 非占用者释放无效
        assert!(m.lock().unwrap().contains_key("1a86:7523#0"));
        release_claim(&m, "1a86:7523#0", 1);
        try_claim(&m, "1a86:7523#0", 3).unwrap();
    }

    // ---- watch 拔出联动（PF 6.6 拔出即关并上抛事件）----
    #[tokio::test]
    async fn watch_detach_triggers_abort_and_event() {
        let tap = UsbTap::new(UsbTapConfig::default());
        let mut rx = tap.subscribe();
        let claimed = tap.claimed.clone();
        let aborts = tap.aborts.clone();
        let events = tap.events.clone();
        // 模拟占用 "1a86:7523#0" 的会话并登记 abort
        let sid = 42u64;
        try_claim(&claimed, "1a86:7523#0", sid).unwrap();
        abort_register(&aborts, &sid.to_string());

        detach_sessions(&claimed, "1a86:7523", &events, &aborts);

        // 上层收到 Detached 事件（broadcast 在 subscribe 后 send 不丢）
        match rx.recv().await.unwrap() {
            UsbEvent::Detached { key, session_id } => {
                assert_eq!(session_id, sid);
                assert_eq!(key, "1a86:7523");
            }
        }
        // abort 触发的可观察效果：中止登记被移除（abort_trigger 语义）
        assert!(!aborts.lock().unwrap().contains_key(&sid.to_string()));
        // 其它设备的占用不受影响
        assert!(!claimed.lock().unwrap().is_empty());
    }

    // ---- open 前段拒绝路径（无硬件依赖）----
    async fn open_expect_err(cfg: UsbTapConfig, params: &str, seg: &str) {
        let tap = UsbTap::new(cfg);
        let (a, _b) = tokio::io::duplex(1024);
        let io = crate::converter::SessionIo::new(Box::new(a));
        let ctx = crate::converter::SessionCtx {
            session_id: 1,
            peer: crate::peer::PeerId::new("12D3KooWPeer"),
            proto: "/peercap/usb/1.0.0".into(),
            params: params.to_string(),
            limits: Default::default(),
            stats: Arc::new(crate::converter::SessionStats::default()),
            on_violation: None,
        };
        let e = tap.open(ctx, io).await.unwrap_err().to_string();
        assert!(e.contains(seg), "{params} → {e}");
    }

    #[tokio::test]
    async fn open_rejects_bad_params_whitelist_overflow() {
        // USB-003 参数非法
        open_expect_err(UsbTapConfig::default(), "not-a-device", "USB-003").await;
        // USB-002 白名单外（FD-3）
        let cfg = UsbTapConfig { devices: vec!["0483:5740".into()], ..Default::default() };
        open_expect_err(cfg, "1a86:7523@0", "USB-002").await;
        // USB-001 会话超限（'*' 全通配放行后仅卡会话上限）
        let cfg = UsbTapConfig { devices: vec!["*".into()], limits: crate::converter::Limits { max_sessions: 0, ..Default::default() }, ..Default::default() };
        open_expect_err(cfg, "1a86:7523@0", "USB-001").await;
        // USB-004 白名单放行但设备不存在（本机无此 VID:PID）
        let cfg = UsbTapConfig { devices: vec!["1d6b:0001".into()], ..Default::default() };
        open_expect_err(cfg, "1d6b:0001@0", "USB-004").await;
    }

    // ---- describe ----
    #[test]
    fn describe_proto() {
        let tap = UsbTap::new(UsbTapConfig::default());
        assert_eq!(tap.proto(), "/peercap/usb/1.0.0");
        assert!(tap.describe().contains("UsbTap"));
    }
}
