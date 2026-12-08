//! M3 网关类转换器两节点全链路验收测试（PFA M3 / FR-CONV-08 / §6.8 / §6.9 / §6.12）
//!
//! 三个 #[tokio::test]，均为"提供端节点（本机资源）+ 消费端节点（open_stream 发起）"
//! 的本地 loopback 全链路：
//! 1. `httpapi_end_to_end`：HttpGw 反向代理 → 内嵌极简 HTTP/1.1 上游；
//!    白名单路径 200 透传 + ACL 未命中 HTTP-002 错误信封（会话继续）。
//! 2. `mqtt_end_to_end`：MqttGw → 内嵌假 broker；CONNECT client_id 改写、
//!    SUBSCRIBE 白名单 SUBACK、PUBLISH 白名单上行、broker → 网关透传下行。
//! 3. `cast_end_to_end`：StreamCast + CastHub；op=provide 拨入后 FrameSink 注入帧
//!    经 fan-out 到达消费端 DATA 帧（12B 帧头 + 裸帧）。
//!
//! 装配样板照抄 m1/m2：NodeConfig{quic_port:0/tcp_port:0/mdns:false/key_file:临时目录}
//! 提供端 Gate = AllowFileGate::from_entries（peer × 协议名，target "*"）。
//!
//! 注：serde_json 不在 fabric-node 依赖面内（测试仅允许动 futures，且其已在
//! [dependencies]），信封 JSON 断言采用手写串构造 + 最小字段提取，等价覆盖线上契约。

use std::sync::{Arc, Mutex};
use std::time::Duration;

use fabric_convert::prelude::*;
use fabric_node::{AuthConfig, ConnState, FabricNode, NodeConfig, TokenStore};
use futures::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_util::codec::Framed;
use tokio_util::compat::Compat;

/// 消费端子流帧通道（open_stream 返回类型）
type GwStream = Framed<Compat<libp2p::Stream>, FrameCodec>;

/// 协议名常量（与转换器 proto() 一致）
const HTTPAPI_PROTO: &str = "/peercap/httpapi/1.0.0";
const MQTT_PROTO: &str = "/peercap/mqtt/1.0.0";
const CAST_PROTO: &str = "/peercap/cast/1.0.0";

/// 拨号/子流建立超时
const DIAL_TIMEOUT: Duration = Duration::from_secs(15);
/// 内嵌服务与本端注册就绪等待（防 broadcast subscribe 前丢帧竞态，cast.rs 测试同口径）
const READY_WAIT: Duration = Duration::from_millis(300);

// ---------- m1/m2 同款装配样板 ----------

/// 临时目录（每次测试独占，先清理旧残留）
fn temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("m3-gateway-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("创建临时目录失败");
    dir
}

/// 按测试错开固定基座端口，避免同机并行测试端口冲突
fn base_port(offset: u16) -> u16 {
    46000u16 + ((std::process::id() % 300) as u16) * 12 + offset
}

/// 节点配置（m1/m2 口径：loopback + mdns 关闭 + 临时密钥；auth 文件隔离进临时目录）
fn node_config(dir: &std::path::Path, quic: u16, tcp: u16) -> NodeConfig {
    NodeConfig {
        quic_port: quic,
        tcp_port: tcp,
        mdns: false,
        dht: false,
        key_file: Some(dir.join(format!("m3-{quic}-{tcp}.key"))),
        allow_file: Some(dir.join(format!("allow-{tcp}.toml"))),
        auth: AuthConfig { tokens_file: Some(dir.join(format!("tokens-{tcp}.toml"))) },
        ..Default::default()
    }
}

/// A 端预签发服务端口令（PF v1.3 4.6.3：必须先于节点装配，明文仅此一次）
fn issue_token(dir: &std::path::Path, tcp_port: u16) -> String {
    let tokens_file = dir.join(format!("tokens-{tcp_port}.toml"));
    let mut tokens = TokenStore::load(&tokens_file).expect("token 库加载");
    let (_rec, plaintext) = tokens.create("m3-it", false, 3600, None).expect("签发口令");
    drop(tokens);
    plaintext
}

/// 等待监听地址就绪，返回首个监听 multiaddr（m1/m2 口径）
async fn wait_listen(node: &FabricNode) -> String {
    for _ in 0..150 {
        if let Some(addr) = node.state().listen_addrs.first() {
            return addr.clone();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("节点监听未就绪（wait_listen 超时）");
}

/// 消费端 open 信封握手：首帧 META OpenRequest（target=资源参数）→ 等提供端
/// Gate 准入后的 ok 应答（此后子流进入转换器协议段，第二帧即协议首帧）
async fn open_handshake(io: &mut GwStream, target: &str, proto: &str) {
    io.send(OpenRequest::open(target).encode().expect("open 信封编码失败"))
        .await
        .expect("open 信封发送失败");
    let ack = io.next().await.expect("open 应答前子流被提供端关闭").expect("open 应答解码失败");
    assert_eq!(ack.kind, FrameKind::Meta, "open 应答须为 META 帧（{proto}）");
    let text = String::from_utf8_lossy(&ack.payload);
    assert!(
        text.contains("\"target\":\"ok\""),
        "open 应答须为 ok 信封（{proto}）: {text}"
    );
}

/// 测试用最小 JSON 整数字段提取（信封键序以 serde 序列化为准；值须为非负整数）
fn json_int(payload: &str, key: &str) -> Option<u64> {
    let pat = format!("\"{key}\":");
    let rest = &payload[payload.find(&pat)? + pat.len()..];
    let end = rest.find(|c: char| !c.is_ascii_digit())?;
    rest[..end].parse().ok()
}

// ---------- httpapi：内嵌极简 HTTP/1.1 上游与响应读取 ----------

/// 极简上游：读请求头到空行即回固定 JSON（GET 无 body；Connection: close 单请求单连接）
async fn spawn_http_upstream() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("内嵌上游监听失败");
    let port = listener.local_addr().expect("内嵌上游地址获取失败").port();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { return };
            tokio::spawn(async move {
                let mut req = Vec::new();
                let mut chunk = [0u8; 1024];
                // 请求头以 \r\n\r\n 收尾；GET 无 body，收满即响应
                while !req.ends_with(b"\r\n\r\n") {
                    match sock.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => req.extend_from_slice(&chunk[..n]),
                    }
                }
                let body: &[u8] = br#"{"ok":true}"#;
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                if sock.write_all(head.as_bytes()).await.is_err() {
                    return;
                }
                let _ = sock.write_all(body).await;
            });
        }
    });
    port
}

/// 读取一次 HTTP 响应：META 信封 + body DATA 帧序列（按信封 body_len 收齐；body_len=0 无 DATA）
async fn read_http_response(io: &mut GwStream) -> (String, Vec<u8>) {
    let mut meta = None;
    while meta.is_none() {
        let f = io.next().await.expect("响应前子流被提供端关闭").expect("响应帧解码失败");
        assert_eq!(f.kind, FrameKind::Meta, "HTTP 响应须以 META 信封开始");
        meta = Some(String::from_utf8_lossy(&f.payload).into_owned());
    }
    let meta = meta.unwrap();
    let body_len = json_int(&meta, "body_len").expect("响应信封应含 body_len") as usize;
    let mut body = Vec::new();
    while body.len() < body_len {
        let f = io.next().await.expect("body 传输中子流被提供端关闭").expect("body 帧解码失败");
        assert_eq!(f.kind, FrameKind::Data, "HTTP body 须为 DATA 帧承载");
        body.extend_from_slice(&f.payload);
    }
    (meta, body)
}

/// AC-M3①：HttpGw 反向代理两节点全链路 —— open 握手 → 白名单路径 200 透传 →
/// ACL 未命中 HTTP-002 错误信封（会话继续）
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn httpapi_end_to_end() {
    let dir = temp_dir("httpapi");
    let base = base_port(0);
    let upstream_port = spawn_http_upstream().await;

    // A 端预签发服务端口令（先于节点装配，强制首协议凭据来源）
    let plaintext = issue_token(&dir, base + 1);

    // 消费端 B 先建：提供端 Gate 需要 B 的 PeerId（m2 同口径）
    let (b, _b_events) = FabricNode::new(node_config(&dir, 0, 0), None, Registry::new())
        .expect("消费端节点创建失败");

    // 提供端 A：注册 HttpGw（指向内嵌上游，白名单 /api/*）+ Gate 放行 B × httpapi
    let mut reg = Registry::new();
    reg.register(Arc::new(
        HttpGw::new(HttpGwConfig {
            base: format!("http://127.0.0.1:{upstream_port}"),
            path_templates: vec!["/api/*".into()],
            ..Default::default()
        })
        .expect("HttpGw 构造失败"),
    ))
    .expect("HttpGw 注册失败");
    let (a, _a_events) = FabricNode::new(
        node_config(&dir, base, base + 1),
        Some(Arc::new(AllowFileGate::from_entries(vec![AllowEntry::new(
            b.peer_id(),
            HTTPAPI_PROTO,
        )]))),
        reg,
    )
    .expect("提供端节点创建失败");

    // 建链（m1/m2 同口径：wait_listen → /p2p/<PeerId> 拼接 → 凭据登记 → dial → wait_connected）
    let a_addr = wait_listen(&a).await;
    let dial_addr = format!("{a_addr}/p2p/{}", a.peer_id());
    let a_short = fabric_node::short_id_of(&a.peer_id()).expect("A 短 id 派生");
    b.add_credential(&a_short, &dial_addr, &plaintext, "m3-a");
    b.dial(&dial_addr).await.expect("消费端拨号失败");
    b.wait_connected(&a.peer_id(), Duration::from_secs(10)).await.expect("连接未建立");
    assert_eq!(b.peer_state(&a.peer_id()), Some(ConnState::Connected), "连接态须为 Connected");
    // 强制首协议（PF v1.3 4.6.4）：open_stream 前置等待口令验证通过（与生产口径一致）
    b.wait_verified(&a.peer_id(), DIAL_TIMEOUT)
        .await
        .expect("口令验证应通过（open_stream 前置条件）");

    // open 握手（target 为空：HttpGw 的资源由自身 ACL 管控，Gate target "*" 全放行）
    let mut io = b
        .open_stream(&dial_addr, HTTPAPI_PROTO, DIAL_TIMEOUT)
        .await
        .expect("httpapi 子流建立失败");
    open_handshake(&mut io, "", HTTPAPI_PROTO).await;

    // ① 白名单路径（/api/* 命中 /api/data）：上游 200 + body 原样透传
    io.send(
        Frame::new(
            FrameKind::Meta,
            0,
            br#"{"method":"GET","path":"/api/data","headers":{},"body_len":0}"#.to_vec(),
        )
        .expect("请求信封构造失败"),
    )
    .await
    .expect("请求信封发送失败");
    let (meta, body) = read_http_response(&mut io).await;
    assert_eq!(json_int(&meta, "status"), Some(200), "白名单路径应 200: {meta}");
    assert!(meta.contains("\"error\":null"), "白名单命中不应有错误信封: {meta}");
    assert_eq!(body, br#"{"ok":true}"#, "上游 body 应原样透传给对端");

    // ② ACL 未命中（/other）：403 + HTTP-002 错误信封，无 body，会话继续
    io.send(
        Frame::new(
            FrameKind::Meta,
            0,
            br#"{"method":"GET","path":"/other","headers":{},"body_len":0}"#.to_vec(),
        )
        .expect("请求信封构造失败"),
    )
    .await
    .expect("请求信封发送失败");
    let (meta, body) = read_http_response(&mut io).await;
    assert_eq!(json_int(&meta, "status"), Some(403), "ACL 未命中应 403: {meta}");
    assert!(meta.contains("HTTP-002"), "错误信封应含 HTTP-002 段位: {meta}");
    assert_eq!(json_int(&meta, "body_len"), Some(0), "拒绝信封 body_len 应为 0");
    assert!(body.is_empty(), "ACL 拒绝不应携带 DATA 帧");

    // 会话收尾：CLOSE 后提供端会话正常结束（http.rs 读到 Close 即返回）
    io.send(Frame::close("m3 httpapi done").expect("CLOSE 帧构造失败"))
        .await
        .expect("CLOSE 发送失败");

    b.shutdown().await.expect("消费端关闭失败");
    a.shutdown().await.expect("提供端关闭失败");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------- mqtt：报文编解码与假 broker ----------

fn mqtt_str(s: &str) -> Vec<u8> {
    let mut out = (s.len() as u16).to_be_bytes().to_vec();
    out.extend_from_slice(s.as_bytes());
    out
}

fn mqtt_varint(mut v: u32) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let b = (v % 128) as u8;
        v /= 128;
        if v > 0 {
            out.push(b | 0x80);
        } else {
            out.push(b);
            break;
        }
    }
    out
}

fn mqtt_packet(byte1: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![byte1];
    out.extend(mqtt_varint(body.len() as u32));
    out.extend_from_slice(body);
    out
}

/// 从累积缓冲提取一个完整报文（与 mqtt.rs 私有实现同布局）
fn mqtt_extract(buf: &mut Vec<u8>) -> Option<(u8, Vec<u8>)> {
    if buf.len() < 2 {
        return None;
    }
    let byte1 = buf[0];
    let mut rem: u32 = 0;
    let mut mul: u32 = 1;
    let mut hdr = 0usize;
    for i in 0..4 {
        let b = *buf.get(1 + i)?;
        hdr = i + 1;
        rem += (b & 0x7F) as u32 * mul;
        if b & 0x80 == 0 {
            break;
        }
        mul *= 128;
        if i == 3 {
            return None; // 4 字节仍有续位 = 畸形
        }
    }
    let total = 1 + hdr + rem as usize;
    if buf.len() < total {
        return None;
    }
    let body = buf[1 + hdr..total].to_vec();
    buf.drain(..total);
    Some((byte1, body))
}

/// 定长前缀字符串解码（off 起两字节大端长度）
fn mqtt_decode_str(buf: &[u8], off: usize) -> Option<String> {
    let n = u16::from_be_bytes([*buf.get(off)?, *buf.get(off + 1)?]) as usize;
    std::str::from_utf8(buf.get(off + 2..off + 2 + n)?).ok().map(str::to_string)
}

/// CONNECT：协议名 "MQTT" + level 4 + clean session + keepalive 60 + client_id
fn mqtt_connect(cid: &str) -> Vec<u8> {
    let mut body = vec![0x00, 0x04];
    body.extend_from_slice(b"MQTT");
    body.push(0x04); // level 4（3.1.1）
    body.push(0x02); // clean session
    body.extend_from_slice(&[0x00, 0x3C]); // keepalive 60s
    body.extend(mqtt_str(cid));
    mqtt_packet(0x10, &body)
}

/// SUBSCRIBE：报文标识 + 单过滤器 + 请求 qos
fn mqtt_subscribe(pid: u16, filter: &str, qos: u8) -> Vec<u8> {
    let mut body = pid.to_be_bytes().to_vec();
    body.extend(mqtt_str(filter));
    body.push(qos);
    mqtt_packet(0x82, &body)
}

/// PUBLISH qos0：主题 + 载荷
fn mqtt_publish_qos0(topic: &str, payload: &[u8]) -> Vec<u8> {
    let mut body = mqtt_str(topic);
    body.extend_from_slice(payload);
    mqtt_packet(0x30, &body)
}

/// 假 broker 观测记录
#[derive(Default)]
struct BrokerSeen {
    client_id: Option<String>,
    pub_topics: Vec<String>,
}

/// 内嵌假 broker：接受一条连接；CONNECT 回 CONNACK；SUBSCRIBE 回 SUBACK（授予 qos0）；
/// 收到首个 PUBLISH 后记录主题并主动下发一帧 PUBLISH（验证 broker → 网关 → 消费端透传）
async fn spawn_fake_broker() -> (u16, Arc<Mutex<BrokerSeen>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("假 broker 监听失败");
    let port = listener.local_addr().expect("假 broker 地址获取失败").port();
    let seen = Arc::new(Mutex::new(BrokerSeen::default()));
    let inner = seen.clone();
    tokio::spawn(async move {
        let Ok((mut sock, _)) = listener.accept().await else { return };
        let mut rbuf = [0u8; 4096];
        let mut acc: Vec<u8> = Vec::new();
        let mut pushed = false;
        loop {
            match sock.read(&mut rbuf).await {
                Ok(0) | Err(_) => return,
                Ok(n) => acc.extend_from_slice(&rbuf[..n]),
            }
            while let Some((byte1, body)) = mqtt_extract(&mut acc) {
                match byte1 >> 4 {
                    1 => {
                        // CONNECT：记录改写后 client_id（偏移 10 = 协议名 7 + level/flags/keepalive 3）
                        let cid = mqtt_decode_str(&body, 10).expect("CONNECT client_id 布局");
                        inner.lock().expect("假 broker 记录锁").client_id = Some(cid);
                        if sock.write_all(&[0x20, 0x02, 0x00, 0x00]).await.is_err() {
                            return;
                        }
                    }
                    8 => {
                        // SUBSCRIBE：回 SUBACK（报文标识 + 授予 qos0）
                        let pid = [body.first().copied().unwrap_or(0), body.get(1).copied().unwrap_or(0)];
                        if sock
                            .write_all(&mqtt_packet(0x90, &[pid[0], pid[1], 0x00]))
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                    3 => {
                        // PUBLISH qos0：记录主题；首个发布后主动下发一帧（透传方向验证）
                        let topic = mqtt_decode_str(&body, 0).expect("PUBLISH topic 布局");
                        inner.lock().expect("假 broker 记录锁").pub_topics.push(topic);
                        if !pushed {
                            pushed = true;
                            let push = mqtt_publish_qos0("test/topic", b"broker-push");
                            if sock.write_all(&push).await.is_err() {
                                return;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    });
    (port, seen)
}

/// 消费端读一个完整 MQTT 报文（DATA 帧按 EOM 收尾重组；网关逐包分帧）
async fn read_mqtt_packet(io: &mut GwStream) -> (u8, Vec<u8>) {
    let mut acc: Vec<u8> = Vec::new();
    loop {
        let f = io.next().await.expect("MQTT 子流被提供端关闭").expect("DATA 帧解码失败");
        assert_eq!(f.kind, FrameKind::Data, "MQTT 透传须为 DATA 帧");
        acc.extend_from_slice(&f.payload);
        if f.is_eom() {
            break;
        }
    }
    mqtt_extract(&mut acc).expect("缓冲内应有完整报文")
}

/// AC-M3②：MqttGw 两节点全链路 —— client_id 改写、白名单订阅/发布、broker 下行透传
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mqtt_end_to_end() {
    let dir = temp_dir("mqtt");
    let base = base_port(2);
    let (broker_port, seen) = spawn_fake_broker().await;

    // A 端预签发服务端口令（先于节点装配，强制首协议凭据来源）
    let plaintext = issue_token(&dir, base + 1);

    // 消费端 B 先建
    let (b, _b_events) = FabricNode::new(node_config(&dir, 0, 0), None, Registry::new())
        .expect("消费端节点创建失败");

    // 提供端 A：MqttGw 指向假 broker，发布/订阅白名单均为 test/#
    let mut reg = Registry::new();
    reg.register(Arc::new(MqttGw::new(MqttGwConfig {
        broker: format!("127.0.0.1:{broker_port}"),
        sub_topics: vec!["test/#".into()],
        pub_topics: vec!["test/#".into()],
        ..Default::default()
    })))
    .expect("MqttGw 注册失败");
    let (a, _a_events) = FabricNode::new(
        node_config(&dir, base, base + 1),
        Some(Arc::new(AllowFileGate::from_entries(vec![AllowEntry::new(
            b.peer_id(),
            MQTT_PROTO,
        )]))),
        reg,
    )
    .expect("提供端节点创建失败");

    // 建链
    let a_addr = wait_listen(&a).await;
    let dial_addr = format!("{a_addr}/p2p/{}", a.peer_id());
    let a_short = fabric_node::short_id_of(&a.peer_id()).expect("A 短 id 派生");
    b.add_credential(&a_short, &dial_addr, &plaintext, "m3-a");
    b.dial(&dial_addr).await.expect("消费端拨号失败");
    b.wait_connected(&a.peer_id(), Duration::from_secs(10)).await.expect("连接未建立");
    assert_eq!(b.peer_state(&a.peer_id()), Some(ConnState::Connected), "连接态须为 Connected");
    // 强制首协议（PF v1.3 4.6.4）：open_stream 前置等待口令验证通过（与生产口径一致）
    b.wait_verified(&a.peer_id(), DIAL_TIMEOUT)
        .await
        .expect("口令验证应通过（open_stream 前置条件）");

    let mut io = b
        .open_stream(&dial_addr, MQTT_PROTO, DIAL_TIMEOUT)
        .await
        .expect("mqtt 子流建立失败");
    open_handshake(&mut io, "", MQTT_PROTO).await;

    // ① CONNECT：网关改写 client_id 后转发 broker，CONNACK 透传回对端
    io.send(Frame::data(mqtt_connect("original-cl")).expect("CONNECT 帧构造失败"))
        .await
        .expect("CONNECT 发送失败");
    let (b1, body) = read_mqtt_packet(&mut io).await;
    assert_eq!(b1, 0x20, "CONNACK 应透传回对端");
    assert_eq!(body, vec![0x00, 0x00], "CONNACK 应为接受（0x00 0x00）");

    // ② SUBSCRIBE 白名单命中（test/# 命中 test/topic）→ 原样转发 broker，SUBACK 透传
    io.send(Frame::data(mqtt_subscribe(9, "test/topic", 0)).expect("SUBSCRIBE 帧构造失败"))
        .await
        .expect("SUBSCRIBE 发送失败");
    let (b1, body) = read_mqtt_packet(&mut io).await;
    assert_eq!(b1, 0x90, "SUBACK 应透传回对端");
    assert_eq!(&body[..3], &[0x00, 0x09, 0x00], "SUBACK 报文标识=9 且授予 qos0");

    // ③ PUBLISH 白名单命中 → 转发 broker；broker 主动下发帧透传回对端
    io.send(
        Frame::data(mqtt_publish_qos0("test/topic", b"m3-payload")).expect("PUBLISH 帧构造失败"),
    )
    .await
    .expect("PUBLISH 发送失败");
    let (b1, body) = read_mqtt_packet(&mut io).await;
    assert_eq!(b1 >> 4, 3, "下行透传应为 PUBLISH");
    let topic = mqtt_decode_str(&body, 0).expect("下行 PUBLISH topic 布局");
    assert_eq!(topic, "test/topic", "下行 PUBLISH 主题");
    assert_eq!(&body[2 + topic.len()..], b"broker-push", "broker → 网关 → 对端透传载荷");

    // ④ broker 观测：client_id 已被网关改写（防冒充），上行主题 = test/topic
    let mut hit: Option<(String, Vec<String>)> = None;
    for _ in 0..50 {
        {
            let s = seen.lock().expect("假 broker 记录锁");
            if !s.pub_topics.is_empty() {
                hit = Some((s.client_id.clone().expect("应先收到 CONNECT"), s.pub_topics.clone()));
            }
        }
        if hit.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (cid, topics) = hit.expect("假 broker 应收到上行 PUBLISH");
    assert!(cid.starts_with("fabric-"), "client_id 应被网关改写为 fabric-*（实测 {cid}）");
    assert_ne!(cid, "original-cl", "client_id 不得保留对端自选值（防冒充）");
    assert_eq!(topics.first().map(String::as_str), Some("test/topic"), "上行主题应命中白名单转发");

    io.send(Frame::close("m3 mqtt done").expect("CLOSE 帧构造失败"))
        .await
        .expect("CLOSE 发送失败");

    b.shutdown().await.expect("消费端关闭失败");
    a.shutdown().await.expect("提供端关闭失败");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------- cast ----------

/// AC-M3③：StreamCast 两节点全链路 —— op=provide 拨入观看 → FrameSink 注入帧 fan-out 到消费端
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cast_end_to_end() {
    let dir = temp_dir("cast");
    let base = base_port(4);

    // A 端预签发服务端口令（先于节点装配，强制首协议凭据来源）
    let plaintext = issue_token(&dir, base + 1);

    // 消费端 B 先建
    let (b, _b_events) = FabricNode::new(node_config(&dir, 0, 0), None, Registry::new())
        .expect("消费端节点创建失败");

    // 提供端 A：StreamCast + 共享 CastHub（channel "ch1" 由本机 provider 注册）
    let hub = Arc::new(CastHub::new());
    let mut reg = Registry::new();
    reg.register(Arc::new(StreamCast::with_hub(CastConfig::default(), hub.clone())))
        .expect("StreamCast 注册失败");
    let (a, _a_events) = FabricNode::new(
        node_config(&dir, base, base + 1),
        Some(Arc::new(AllowFileGate::from_entries(vec![AllowEntry::new(
            b.peer_id(),
            CAST_PROTO,
        )]))),
        reg,
    )
    .expect("提供端节点创建失败");

    // 本机 provider 创建 channel 并持有帧注入口（反馈/事件接收端仅保活）
    let (sink, _fb_rx, _ev_rx) = hub.provide("ch1").expect("channel 注册失败");

    // 建链
    let a_addr = wait_listen(&a).await;
    let dial_addr = format!("{a_addr}/p2p/{}", a.peer_id());
    let a_short = fabric_node::short_id_of(&a.peer_id()).expect("A 短 id 派生");
    b.add_credential(&a_short, &dial_addr, &plaintext, "m3-a");
    b.dial(&dial_addr).await.expect("消费端拨号失败");
    b.wait_connected(&a.peer_id(), Duration::from_secs(10)).await.expect("连接未建立");
    assert_eq!(b.peer_state(&a.peer_id()), Some(ConnState::Connected), "连接态须为 Connected");
    // 强制首协议（PF v1.3 4.6.4）：open_stream 前置等待口令验证通过（与生产口径一致）
    b.wait_verified(&a.peer_id(), DIAL_TIMEOUT)
        .await
        .expect("口令验证应通过（open_stream 前置条件）");

    // open 握手：target = channel 名（Gate target "*" 放行）
    let mut io = b
        .open_stream(&dial_addr, CAST_PROTO, DIAL_TIMEOUT)
        .await
        .expect("cast 子流建立失败");
    open_handshake(&mut io, "ch1", CAST_PROTO).await;

    // 角色信封（子流第二帧 META）：op=provide = 对端 viewer 拨入观看本机 channel
    io.send(
        Frame::new(FrameKind::Meta, 0, br#"{"op":"provide"}"#.to_vec())
            .expect("角色信封构造失败"),
    )
    .await
    .expect("角色信封发送失败");

    // 等提供端完成观众注册（broadcast subscribe 之前的 sink.send 会丢帧，cast.rs 测试同口径）
    tokio::time::sleep(READY_WAIT).await;

    // provider 注入一帧 → fan-out → 消费端 DATA 帧（12B 帧头 + 裸帧）
    sink.send(b"m3-cast-frame".as_slice()).expect("帧注入失败");
    let f = tokio::time::timeout(Duration::from_secs(10), io.next())
        .await
        .expect("cast 帧超时未到达")
        .expect("cast 子流被提供端关闭")
        .expect("DATA 帧解码失败");
    assert_eq!(f.kind, FrameKind::Data, "cast 帧须为 DATA 承载（FR-CAST-02 降级条款）");
    let (stream, seq, _ts) = fabric_convert::converters::cast::parse_frame_header(&f.payload)
        .expect("12B 帧头解析失败");
    assert_eq!((stream, seq), (0, 0), "帧头应为 stream=0 seq=0");
    assert_eq!(&f.payload[12..], b"m3-cast-frame", "帧载荷应原样到达消费端");

    // 会话收尾：CLOSE 后 provider 会话正常退出（FR-CAST-05）
    io.send(Frame::close("m3 cast done").expect("CLOSE 帧构造失败"))
        .await
        .expect("CLOSE 发送失败");

    b.shutdown().await.expect("消费端关闭失败");
    a.shutdown().await.expect("提供端关闭失败");
    let _ = std::fs::remove_dir_all(&dir);
}
