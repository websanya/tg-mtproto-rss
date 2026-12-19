# syntax=docker/dockerfile:1.10

FROM rust:1.99-bookworm@sha256:e6f2cff35d0f309acf8433b4f05878ed77092602c5065cc81801177da0bb3a9c AS builder

ARG GIT_SHA=dev
ENV GIT_SHA=${GIT_SHA}
ENV CARGO_NET_RETRY=10

WORKDIR /src

# Install cargo-auditable for embedded dependency metadata in the release binary.
RUN cargo install --locked cargo-auditable

COPY Cargo.toml Cargo.lock ./
COPY src ./src

RUN cargo auditable build --release --locked \
    && mkdir -p /data \
    && chown 65532:65532 /data

FROM gcr.io/distroless/cc-debian12:nonroot@sha256:9dac0a79194e45a7da0158a9c6da57b217585af0786db3845d1f0ec1a0dd182f

LABEL org.opencontainers.image.title="tg-mtproto-rss" \
      org.opencontainers.image.description="Passive event-driven Rust MTProto Telegram-to-RSS 2.0 bridge" \
      org.opencontainers.image.source="https://github.com/websanya/tg-mtproto-rss" \
      org.opencontainers.image.licenses="MIT OR Apache-2.0"

COPY --from=builder /src/target/release/tg-mtproto-rss /usr/local/bin/tg-mtproto-rss
COPY --from=builder --chown=65532:65532 /data /var/lib/tg-mtproto-rss

USER 65532:65532
EXPOSE 18106

HEALTHCHECK --interval=30s --timeout=5s --start-period=15s --retries=3 \
  CMD ["/usr/local/bin/tg-mtproto-rss", "--config", "/etc/tg-mtproto-rss/config.toml", "--healthcheck"]

ENTRYPOINT ["/usr/local/bin/tg-mtproto-rss"]
CMD ["--config", "/etc/tg-mtproto-rss/config.toml"]
