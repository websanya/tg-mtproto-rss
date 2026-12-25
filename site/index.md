# tg-mtproto-rss

tg-mtproto-rss gives an empty channel a one-time bounded seed of up to cold_start_seed_limit latest posts (default 15), then stays strictly passive on stream_updates with zero polling loops, keeps recent posts in a cleaned SQLite ring buffer, and serves authenticated RSS 2.0 feeds for Miniflux, FreshRSS, or local LLM tools.

Connects using your own Telegram api_id and api_hash. Passive update listening lowers flood risk, yet you remain responsible for complying with Telegram's Terms of Service. Use a dedicated spare account and protect session.json.

## Design choices

- Zero polling. Seeds an empty channel once with up to cold_start_seed_limit latest posts (default 15, 0 disables), then stays strictly passive on grammers-client stream_updates. Never calls GetHistory in loops, avoiding aggressive scraping traffic.
- SQLite ring buffer. Bundled rusqlite in WAL mode keeps the latest N posts per channel (max_posts_per_channel) with zero external database dependencies.
- SOCKS5 isolation. Routes MTProto traffic over a dedicated SOCKS5 proxy when configured while keeping RSS HTTP strictly on loopback.
- Hardened by default. Echo-free 2FA login via rpassword, 0600 session.json, fail-closed Bearer auth on /feed/:slug, and a non-root systemd unit.

## One-time login and setup

```bash
tg-mtproto-rss --config /etc/tg-mtproto-rss/config.toml --dry-run

sudo systemd-run --pty --uid=tg-mtproto-rss --gid=tg-mtproto-rss \
  -p EnvironmentFile=/etc/tg-mtproto-rss/runtime.env \
  /usr/local/bin/tg-mtproto-rss --config /etc/tg-mtproto-rss/config.toml --login
```

## Frequently asked questions

### Does it backfill old channel history?

By default an empty channel gets a one-time seed of up to 15 latest posts (cold_start_seed_limit, set 0 to disable). After the seed only live updates are recorded, with zero history polling.

### Does it download or proxy media files?

No. skip_media_only (default true) skips media-only posts without captions, and false keeps [Photo]/[Document] placeholders. strip_trailing_promo trims trailing subscribe and footer lines. RSS items carry cleaned post text and direct t.me/c/... links, so disk and bandwidth stay tiny.

### Why is it separate from station-suite?

A Rust MTProto-to-RSS bridge has a broader audience, a different Telegram ToS risk profile, and an independent grammers release cadence.

Source: https://github.com/websanya/tg-mtproto-rss
