# Changelog（NFR-MNT-01：版本化与变更通告记录）

## 版本策略（M4 起生效，FR-BIND-07 / PF §8.1）

- crate 族（fabric / fabric-node / fabric-convert / fabric-tun）与 CLI 从 **0.1.0 起**做 semver 兼容承诺：同一 minor 内的 patch 升级完全兼容。
- **破坏性变更**（公开 API 签名、帧契约、协议名、配置键的移除或语义变更）：提前一个里程碑通告（本文件 Unreleased 节标注 BREAKING）并双版本并行一个周期。
- 0.x 阶段口径：minor 升级为兼容集升级点（0.x.y 中 x 变更承载上述通告制破坏性变更）；1.0.0 起 minor 升级即承载通告制破坏性变更。
- 上层消费面：Rust 上层经 fabric facade（git 依赖锁定 rev 或 semver 版本）；绑定包 fabric_flutter 的 Dart API 配套矩阵登记于绑定包自身 CHANGELOG（随绑定包交付）。

## Unreleased（0.1.0 初始版本，首次提交基线）

### BREAKING —— 交付形态变更（137 条，C ABI 通用二进制）

- 新增 `fabric-ffi` crate（C ABI facade，crate-type = cdylib + staticlib）：node/session/converter/codec/blockstream/cast 六模块约 50 个 `extern "C"` 符号 + 5 组回调结构 + fabric.h 头文件契约（header.rs 同步断言测试守护）。上层消费形态从跨仓源码依赖改为**二进制资产消费**（GitHub release：fabric-ffi-{tag}-*.zip 五端资产，FR-BIND-08 ABI 版本锚定）。fabric facade 保持 FR-BIND-06 审计口径（Rust 上层仅 FFI 声明，无源码依赖）。
- `NodeEvent` / `Limits` 补 `Serialize/Deserialize`（FFI JSON 载荷需要）。

### M1 —— 连接域与会话域骨架

- fabric-node：QUIC+TCP 双栈 4001、三级发现（mDNS / rendezvous / DHT）、连接状态机、EventStream、`open_stream` 公开 API。
- fabric-convert：统一帧格式（附录 B）、未认证流量预算、违规治理、逐流背压、Gate 挂钩 + DefaultDenyGate + allow.toml、Converter 注册表。
- CLI：`id init` / `discover` / `allow` / `tunnel open`（echo 联调）/ `relay run` / `serve` / `status`；systemd unit；优雅停机。

### M2 —— 传输类转换器

- tcp / udp / uds / serial（feature=serial 门控）转换器 + `tunnel open` 扩展 + `[[tunnel]]` 声明式拉起。

### M3 —— 应用类转换器

- BlockStream（块传输 + ACK 窗口 + 续传，PF 6.7）、HttpGw（反向代理 + SSRF 防护，PF 6.8）、MqttGw（client_id 改写 + 双白名单，PF 6.9）、StreamCast（provide/watch + fan-out，PF 6.12）、UsbTap（feature=usb 门控，PF 6.13）、TunIp（fabric-tun crate + 稳定 IP 映射，PF 6.10）。
- CLI `gw http` / `gw mqtt`；facade 重导出 fabric-tun。

### M4 —— 加固与独立发布（本轮，进行中）

- Dockerfile（多阶段 + distroless）与 .dockerignore（AC-M4-04）。
- 部署文档（deploy/部署指南.md：配置项全表 / 权限矩阵 / 升级与回滚 / 监控接入）。
- 版本策略确立（本文档；git tag 与镜像发布随用户提交决策执行）。
- 交叉编译矩阵验证（本机可用 target；android/ios target 未装延后）。
- 延后项（用户 2026-11-28 决策，见 .work/待办计划.md）：cargo-fuzz 全转换器、NAT 矩阵实机、性能基线入库、7×24h soak、断电恢复实机、PeerCap W6 联调、绑定包 fabric_flutter 全量。
