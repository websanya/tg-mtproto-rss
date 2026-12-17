# tg-mtproto-rss

[English](README.md) | [Страница проекта](https://websanya.github.io/tg-mtproto-rss/ru/)

Пассивный событийный мост из закрытых Telegram-каналов в RSS 2.0 на Rust (`grammers`). Демон подписывается только на входящие обновления и отдает ленты с Bearer-авторизацией из локального кольцевого буфера SQLite.

Утилита подключается к Telegram как MTProto-клиент с вашими `api_id` и `api_hash`. Полного обхода истории и периодического поллинга нет, что снижает риск флуд-блокировок, но ответственность за соблюдение правил Telegram остается на вас. Используйте отдельный резервный аккаунт и храните `session.json` закрытым.

## Как это устроено

- Слушает поток входящих обновлений `grammers-client` без поллинга и вызовов `GetHistory`.
- Умеет ходить в MTProto через SOCKS5-прокси (`proxy_url = "socks5://127.0.0.1:1080"`).
- Хранит последние N постов на каждый канал во встроенном SQLite (`max_posts_per_channel`, режим WAL).
- Читает 2FA-пароль без вывода на экран (`rpassword`) и сохраняет `session.json` с правами `0600`.
- По умолчанию слушает `127.0.0.1:18106` и не стартует без `TG_RSS_TOKEN` для `/feed/:slug`.
- В комплекте идет изолированный systemd-юнит без прав root (`deploy/tg-mtproto-rss.service`).

## Чего здесь нет

- Выгрузки старой истории. Посты попадают в RSS только после запуска демона.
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
```

Добавьте полученные `channel_id` в `/etc/tg-mtproto-rss/config.toml` (по образцу `config/tg-mtproto-rss.example.toml`) и включите `tg-mtproto-rss.service`.

## Проверка релизов

```bash
gh attestation verify tg-mtproto-rss-x86_64-unknown-linux-gnu --repo websanya/tg-mtproto-rss
```

## Лицензия

Двойная лицензия [MIT](LICENSE-MIT) или Apache-2.0 на ваш выбор.
