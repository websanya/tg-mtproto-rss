# Docker Compose, Miniflux, and FreshRSS setup

## 1. Prepare `.env` and `config/config.toml`

Create `.env` (`chmod 0600 .env`) with your spare Telegram API credentials and random secrets:

```bash
TG_API_ID=12345678
TG_API_HASH=0123456789abcdef0123456789abcdef
TG_SESSION_KEY=$(openssl rand -hex 32)
TG_RSS_TOKEN=$(openssl rand -hex 24)
```

Copy `config/tg-mtproto-rss.example.toml` to `config/config.toml`. Inside Docker, bind the daemon to `0.0.0.0:18106` while keeping the host port in `compose.yaml` locked to `127.0.0.1:18106:18106`:

```toml
listen = "0.0.0.0:18106"
db_path = "/var/lib/tg-mtproto-rss/posts.db"
session_path = "/var/lib/tg-mtproto-rss/session.json"
max_posts_per_channel = 50
```

## 2. One-time interactive login

```bash
docker compose run --rm -it tg-mtproto-rss --config /etc/tg-mtproto-rss/config.toml --login
docker compose run --rm -it tg-mtproto-rss --config /etc/tg-mtproto-rss/config.toml --list-channels
docker compose run --rm -it tg-mtproto-rss --config /etc/tg-mtproto-rss/config.toml --list-channels --private-only
```

Add the returned `[[channels]]` entries into `config/config.toml`, then start the daemon:

```bash
docker compose up -d
```

## 3. Connect Miniflux or FreshRSS

- Feed URL: `http://127.0.0.1:18106/feed/<slug>` (or `http://tg-mtproto-rss:18106/feed/<slug>` on a shared internal Docker network).
- Authentication: send header `Authorization: Bearer <TG_RSS_TOKEN>` (in Miniflux, set a custom request header or place an internal loopback reverse proxy that injects the Bearer header).
- Never expose `/feed/<slug>` on the public internet: private channel feeds are strictly for personal reading.
