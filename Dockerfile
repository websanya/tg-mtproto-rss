# syntax=docker/dockerfile:1.10

FROM rust:1.100-trixie@sha256:a3425cc9e3be1e8aca3742fa9d3e149779c8c53f444da067f6747d5d0d6af882 AS builder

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

FROM gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd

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
