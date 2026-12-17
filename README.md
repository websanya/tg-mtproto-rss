# tg-mtproto-rss

[Русский](README.ru.md) | [Project page](https://websanya.github.io/tg-mtproto-rss/)

A passive, event-driven MTProto Telegram-to-RSS bridge written in Rust on top of `grammers`. It listens for incoming channel posts and serves them as authenticated RSS 2.0 feeds from a local SQLite ring buffer.

This tool connects as a Telegram client using your own `api_id` and `api_hash`. It never polls or scrapes channel history (only passive update subscriptions), which lowers flood risk, but you remain responsible for following Telegram's Terms of Service. Use a dedicated account and keep `session.json` private.

## How it works

- Subscribes to live MTProto updates via `grammers-client` with zero polling loops and zero `GetHistory` calls.
- Supports routing MTProto traffic through a SOCKS5 proxy (`proxy_url = "socks5://127.0.0.1:1080"`).
- Keeps the latest N posts per configured channel in bundled SQLite (`max_posts_per_channel`, WAL mode).
- Reads 2FA passwords without terminal echo (`rpassword`) and writes `session.json` with `0600` permissions.
- Binds `127.0.0.1:18106` by default and fails closed without `TG_RSS_TOKEN` on `/feed/:slug`.
- Ships with a hardened non-root systemd unit (`deploy/tg-mtproto-rss.service`).

## Non-goals

- No historical backfill. Posts appear in the feed after the daemon is running and subscribed.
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
```

Put the returned channel IDs into `config/tg-mtproto-rss.example.toml` (copied to `/etc/tg-mtproto-rss/config.toml`), then enable `tg-mtproto-rss.service`.

## Verifying releases

```bash
gh attestation verify tg-mtproto-rss-x86_64-unknown-linux-gnu --repo websanya/tg-mtproto-rss
```

## License

Dual-licensed under [MIT](LICENSE-MIT) or Apache-2.0 at your option.
