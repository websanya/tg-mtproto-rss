# tg-mtproto-rss

[English](README.md) | [Страница проекта](https://websanya.github.io/tg-mtproto-rss/ru/)

[![CI](https://github.com/websanya/tg-mtproto-rss/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/websanya/tg-mtproto-rss/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/websanya/tg-mtproto-rss)](https://github.com/websanya/tg-mtproto-rss/releases/latest)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/License-MIT%20OR%20Apache--2.0-green)](#лицензия)

Пассивный событийный мост из закрытых Telegram-каналов в RSS 2.0 на Rust (`grammers`). Демон подписывается только на входящие обновления и отдает ленты с Bearer-авторизацией из локального кольцевого буфера SQLite.

Утилита подключается к Telegram как пользовательский MTProto-клиент с вашими `api_id` и `api_hash`. Помимо разовой ограниченной начальной выгрузки для пустых каналов (`cold_start_seed_limit`, по умолчанию `15`), обхода истории и периодического поллинга нет: дальше демон строго пассивен на `stream_updates`, что снижает риск флуд-блокировок, но **любой MTProto-юзербот несет реальный риск бана аккаунта по правилам Telegram ToS**. Используйте отдельный резервный аккаунт с реальной SIM, храните `session.json` закрытым и никогда не запускайте два процесса с одной сессией.

## Как это устроено

- Слушает поток входящих обновлений `grammers-client` (`NewMessage` и `MessageEdited`) без циклов поллинга.
- Разовая ограниченная начальная выгрузка (`cold_start_seed_limit`, по умолчанию `15`): каналам с пустым буфером при первом старте подхватываются последние посты, чтобы лента не была пустой; после этого демон строго пассивен на `stream_updates`, без выгрузки истории.
- Шифрует `session.json` на диске (`ChaCha20` + `HMAC-SHA256` Encrypt-then-MAC ключом `TG_SESSION_KEY` из 64 hex-символов, например `openssl rand -hex 32`), выставляет права `0600` и держит эксклюзивный OS-лок (`session.json.lock`) для защиты от `AUTH_KEY_DUPLICATED`.
- Честно отрабатывает `FLOOD_WAIT_X` со случайным jitter вместо бесконечного цикла рестартов, останавливается с кодом `78` (`RestartPreventExitStatus=78`) на фатальных ошибках (`AUTH_KEY_DUPLICATED`, `SESSION_REVOKED`, `USER_DEACTIVATED_BAN`) и сбрасывает `pts` каждые 60 секунд.
- Конвертирует Telegram entities в безопасный HTML с точными UTF-16 offsets, склеивает альбомы (`grouped_id`) под первым `<guid>`; посты только с медиа без текста пропускаются по умолчанию (`skip_media_only = true`, поставьте `false`, чтобы вернуть заглушки `[Photo]`, `[Document]` и др.).
- Обрезает хвостовые рекламные строки и подписи каналов (`strip_trailing_promo`), чтобы рекламный футер не попадал в ленту.
- Умеет ходить в MTProto через SOCKS5-прокси (`proxy_url = "socks5://127.0.0.1:1080"`).
- Хранит последние N постов на каждый канал во встроенном SQLite (`max_posts_per_channel`, режим WAL).
- Отдает `/healthz` (liveness) и `/readyz` (readiness), а также две скалярные метрики: `mtproto_seeded_posts_total` (посты, добавленные начальной выгрузкой) и `mtproto_ingested_posts_total` (посты из живого потока обновлений).
- Читает 2FA-пароль без вывода на экран (`rpassword`), по умолчанию слушает `127.0.0.1:18106` и не стартует без `TG_RSS_TOKEN` для `/feed/:slug`.
- В комплекте идет изолированный systemd-юнит без прав root (`deploy/tg-mtproto-rss.service`).

## Чего здесь нет

- Полной выгрузки старой истории: кроме разовой начальной выгрузки пустых каналов (`cold_start_seed_limit`), посты попадают в RSS только после запуска демона и подписки на обновления.
- Скачивания и проксирования медиа. В ленту уходит текст и ссылка `t.me/c/...`.
- Публичного многопользовательского режима. Сервис рассчитан на локальные RSS-читалки (Miniflux, FreshRSS) или MCP-сервер.

## Запуск

Проверьте конфиг и выполните одноразовый вход от имени сервисного пользователя (нужен TTY, по SSH запускайте с `-t`):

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

Добавьте полученные `channel_id` в `/etc/tg-mtproto-rss/config.toml` (по образцу `config/tg-mtproto-rss.example.toml`) и включите `tg-mtproto-rss.service`.

## Проверка релизов

```bash
gh attestation verify tg-mtproto-rss-x86_64-unknown-linux-gnu --repo websanya/tg-mtproto-rss
```

## Docker Compose (рекомендуемый способ для self-hosting)

На каждый релизный тег в GHCR публикуются multi-arch образы (`linux/amd64`, `linux/arm64`, non-root `distroless`, `ghcr.io/websanya/tg-mtproto-rss`). Полный рецепт `.env`, одноразового `--login` и подключения Miniflux / FreshRSS лежит в [docs/integrations/miniflux-freshrss.md](docs/integrations/miniflux-freshrss.md).

```bash
docker compose run --rm -it tg-mtproto-rss --config /etc/tg-mtproto-rss/config.toml --login
docker compose up -d
```

## Другие проекты автора

- [tonearm](https://websanya.github.io/tonearm/ru/): headless-демон Apple Music на Rust (HTTP/MP3, REST/SSE, MCP, voice-webhook)
- [station-suite](https://websanya.github.io/station-suite/ru/): аппаратный LED-демон, телеметрия и MCP-сервер для рутованных умных колонок
- [Все проекты websanya](https://websanya.github.io/ru/)

---

[Поддержать разработку tg-mtproto-rss на Boosty](https://boosty.to/websanya)

## Лицензия

Двойная лицензия [MIT](LICENSE-MIT) или [Apache-2.0](LICENSE-APACHE) на ваш выбор.
