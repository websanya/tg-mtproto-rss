# syntax=docker/dockerfile:1.10

FROM rust:1.90-bookworm@sha256:3914072ca0c3b8aad871db9169a651ccfce30cf58303e5d6f2db16d1d8a7e58f AS builder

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
