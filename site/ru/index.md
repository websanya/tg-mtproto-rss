# tg-mtproto-rss

tg-mtproto-rss подписывается на входящие обновления MTProto без поллинга и парсинга истории, складывает свежие посты во встроенный кольцевой буфер SQLite и отдает защищенные RSS 2.0 ленты для Miniflux, FreshRSS или MCP-сервера.

Подключение идет через ваши api_id и api_hash. Пассивный режим снижает риск флуд-блокировок, но ответственность за соблюдение правил Telegram остается на вас. Используйте отдельный резервный аккаунт и храните session.json закрытым.

## Архитектурные решения

- Без поллинга. Слушает только живой поток обновлений grammers-client. Не дергает GetHistory по таймеру и не скрейпит архивы.
- Кольцевой буфер SQLite. Встроенный rusqlite в режиме WAL хранит последние N постов на каждый канал без внешней СУБД.
- Изоляция через SOCKS5. Умеет пускать MTProto-трафик через отдельный SOCKS5-прокси, оставляя HTTP-раздачу RSS строго на loopback.
- Безопасность по умолчанию. Ввод 2FA-пароля без эха (rpassword), права 0600 на session.json, fail-closed Bearer-авторизация на /feed/:slug и юнит systemd без root.

## Одноразовый вход и запуск

```bash
tg-mtproto-rss --config /etc/tg-mtproto-rss/config.toml --dry-run

sudo systemd-run --pty --uid=tg-mtproto-rss --gid=tg-mtproto-rss \
  -p EnvironmentFile=/etc/tg-mtproto-rss/runtime.env \
  /usr/local/bin/tg-mtproto-rss --config /etc/tg-mtproto-rss/config.toml --login
```

## Частые вопросы

### Выгружается ли старая история канала?

Нет. В ленту попадают только новые посты, пришедшие после запуска демона, чтобы не создавать лишнюю нагрузку на MTProto API.

### Скачиваются ли фото и видео?

Нет. В RSS уходит очищенный текст и прямая ссылка t.me/c/..., поэтому база остается компактной.

### Почему проект вынесен отдельно от station-suite?

Мост полезен и вне умных колонок (для Miniflux и FreshRSS), имеет отдельный профиль рисков Telegram ToS и свой цикл обновлений grammers.

Source: https://github.com/websanya/tg-mtproto-rss
