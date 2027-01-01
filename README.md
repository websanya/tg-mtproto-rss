# tg-mtproto-rss

[Русский](README.ru.md) | [Project page](https://websanya.github.io/tg-mtproto-rss/)

[![CI](https://github.com/websanya/tg-mtproto-rss/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/websanya/tg-mtproto-rss/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/websanya/tg-mtproto-rss)](https://github.com/websanya/tg-mtproto-rss/releases/latest)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/License-MIT%20OR%20Apache--2.0-green)](#license)

A passive, event-driven MTProto Telegram-to-RSS bridge written in Rust on top of `grammers`. It listens for incoming channel posts and serves them as authenticated RSS 2.0 feeds from a local SQLite ring buffer.

This tool connects as a Telegram user client using your own `api_id` and `api_hash`. Besides a one-time, bounded cold-start seed for empty channels (`cold_start_seed_limit`, default `15`), it never polls or scrapes channel history and stays strictly passive on `stream_updates`, which lowers flood risk, but **running any MTProto userbot carries real account ban risk under Telegram's Terms of Service**. Use a dedicated spare account with a real SIM, keep `session.json` private, and never run two processes against the same session file.

## How it works

- Subscribes to live MTProto updates (`NewMessage` and `MessageEdited`) via `grammers-client` with zero polling loops.
- One-time bounded cold-start seed (`cold_start_seed_limit`, default `15`): channels whose ring buffer is still empty at first start get their latest posts seeded once, so a fresh feed is not empty; after the seed the daemon stays strictly passive on `stream_updates` with no history polling.
- Encrypts `session.json` at rest (`ChaCha20` + `HMAC-SHA256` Encrypt-then-MAC using a 64-hex-char `TG_SESSION_KEY` from `openssl rand -hex 32`), enforces `0600` permissions, and holds an exclusive OS file lock (`session.json.lock`) to prevent `AUTH_KEY_DUPLICATED`.
- Honors `FLOOD_WAIT_X` with jitter instead of tight retry loops, exits with code `78` (`RestartPreventExitStatus=78`) on fatal auth errors (`AUTH_KEY_DUPLICATED`, `SESSION_REVOKED`, `USER_DEACTIVATED_BAN`), and persists `pts` state every 60 seconds.
- Converts Telegram formatting entities to safe HTML using exact UTF-16 code-unit offsets, merges album items (`grouped_id`) under the earliest `<guid>`, and skips media-only posts by default (`skip_media_only = true`; set it to `false` to keep `[Photo]`/`[Document]` placeholders).
- Trims trailing promotional lines and channel caption footers from post text (`strip_trailing_promo`).
- Supports routing MTProto traffic through a SOCKS5 proxy (`proxy_url = "socks5://127.0.0.1:1080"`).
- Keeps the latest N posts per configured channel in bundled SQLite (`max_posts_per_channel`, WAL mode).
- Serves `/healthz` and `/readyz` probes plus two scalar metrics: `mtproto_seeded_posts_total` (posts written by the cold-start seed) and `mtproto_ingested_posts_total` (posts ingested from the live update stream).
- Reads 2FA passwords without terminal echo (`rpassword`), binds `127.0.0.1:18106` by default, and fails closed without `TG_RSS_TOKEN` on `/feed/:slug`.
- Ships with a hardened non-root systemd unit (`deploy/tg-mtproto-rss.service`).

## Non-goals

- No historical backfill beyond the one-time cold-start seed for empty channels. Posts appear in the feed after the daemon is running and subscribed.
- No media proxying or file downloads. Entries carry cleaned text and direct `t.me/c/...` links.
- Not a public multi-tenant service. It is meant for loopback or private VPN readers (Miniflux, FreshRSS, or an MCP server).

## Setup

Validate your config first, then run a one-time interactive login as the service user (requires a TTY, so pass `ssh -t` over SSH):

```bash
tg-mtproto-rss --config /etc/tg-mtproto-rss/config.toml --dry-run

sudo systemd-run --pty --uid=tg-mtproto-rss --gid=tg-mtproto-rss \
  -p EnvironmentFile=/etc/tg-mtproto-rss/runtime.env \
  /usr/local/bin/tg-mtproto-rss --config /etc/tg-mtproto-rss/config.toml --login

sudo systemd-run --pty --uid=tg-mtproto-rss --gid=tg-mtproto-rss \
  -p EnvironmentFile=/etc/tg-mtproto-rss/runtime.env \
  /usr/local/bin/tg-mtproto-rss --config /etc/tg-mtproto-rss/config.toml --list-channels

sudo systemd-run --pty --uid=tg-mtproto-rss --gid=tg-mtproto-rss \
  -p EnvironmentFile=/etc/tg-mtproto-rss/runtime.env \
  /usr/local/bin/tg-mtproto-rss --config /etc/tg-mtproto-rss/config.toml --list-channels --private-only
```

Put the returned channel IDs into `config/tg-mtproto-rss.example.toml` (copied to `/etc/tg-mtproto-rss/config.toml`), then enable `tg-mtproto-rss.service`.

## Verifying releases

```bash
gh attestation verify tg-mtproto-rss-x86_64-unknown-linux-gnu --repo websanya/tg-mtproto-rss
```

## Docker Compose (recommended for self-hosting)

Multi-arch images (`linux/amd64`, `linux/arm64`, non-root `distroless`) are published to GHCR on each release tag (`ghcr.io/websanya/tg-mtproto-rss`). See [docs/integrations/miniflux-freshrss.md](docs/integrations/miniflux-freshrss.md) for the complete `.env`, interactive `--login`, and Miniflux / FreshRSS setup.

```bash
docker compose run --rm -it tg-mtproto-rss --config /etc/tg-mtproto-rss/config.toml --login
docker compose up -d
```

## Other projects

- [tonearm](https://websanya.github.io/tonearm/): headless Apple Music daemon in Rust (HTTP/MP3, REST/SSE, MCP, voice webhook)
- [station-suite](https://websanya.github.io/station-suite/): hardware LED/telemetry daemon and MCP server for rooted smart speakers
- [All projects by websanya](https://websanya.github.io/)

---

[Support development of tg-mtproto-rss on Boosty](https://boosty.to/websanya)

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE) at your option.
