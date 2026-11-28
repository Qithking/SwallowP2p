# PeerFabric 独立部署镜像（M4 交付，PFA §4.4 多阶段模板）
# 构建上下文仅含 workspace 源码（见 .dockerignore）；运行层 distroless 缩小攻击面（PFA §8 风险 10 对策）
FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --bin fabric

FROM gcr.io/distroless/cc-bookworm
COPY --from=build /src/target/release/fabric /usr/local/bin/fabric
VOLUME /etc/fabric /var/lib/fabric
# 连接域默认监听端口（QUIC+TCP 双栈 4001，fabric.toml 可改）
EXPOSE 4001
ENTRYPOINT ["fabric", "serve", "--config", "/etc/fabric/fabric.toml"]
