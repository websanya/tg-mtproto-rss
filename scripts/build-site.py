#!/usr/bin/env python3
"""Deterministic static site, SEO, and GEO generator for tg-mtproto-rss."""

from __future__ import annotations

import argparse
import html
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SITE = ROOT / "site"
CHANGELOG = ROOT / "CHANGELOG.md"

REPO = "tg-mtproto-rss"
VERSION = "0.3.0"
RELEASE_DATE = "2026-12-25"
ORIGIN = "https://websanya.github.io"
BASE_URL = f"{ORIGIN}/{REPO}/"
RU_URL = f"{ORIGIN}/{REPO}/ru/"
GH_URL = f"https://github.com/websanya/{REPO}"
RELATED_EN = f"{ORIGIN}/station-suite/"
RELATED_RU = f"{ORIGIN}/station-suite/ru/"

PERSON_ID = "https://websanya.ru/#/schema/person/d2396e7429f1981ab0b746873ae3a117"
PERSON_SAME_AS = [
    "https://github.com/websanya",
    "https://t.me/websanya",
    "https://habr.com/ru/users/websanya/",
    "https://contacts.usetech.ru/websanya/",
]

CSP = (
    "default-src 'self'; script-src 'self'; style-src 'self'; font-src 'self'; "
    "img-src 'self' data:; object-src 'none'; base-uri 'self'; form-action 'none';"
)


def nbsp_ru(text: str) -> str:
    return re.sub(r"(^|[\s(«])([вксоуиаяВКСОУИАЯ])\s+", lambda m: f"{m.group(1)}{m.group(2)}\u00A0", text)


CONTENT = {
    "en": {
        "lang": "en",
        "locale": "en_US",
        "alt_locale": "ru_RU",
        "url": BASE_URL,
        "alt_url": RU_URL,
        "md_url": f"{BASE_URL}index.md",
        "og_image": f"{BASE_URL}og-image.png",
        "og_alt": "tg-mtproto-rss passive Rust MTProto Telegram-to-RSS bridge",
        "title": "tg-mtproto-rss | Passive Rust MTProto Telegram-to-RSS bridge",
        "description": "Passive event-driven Rust MTProto Telegram-to-RSS 2.0 bridge on grammers with SOCKS5 proxy, SQLite ring buffer, and fail-closed auth.",
        "eyebrow": f"Rust · grammers 0.12 · v{VERSION}",
        "h1": "Passive Rust MTProto bridge from private Telegram channels to RSS",
        "lead": (
            "tg-mtproto-rss gives an empty channel a one-time bounded seed of up to "
            "cold_start_seed_limit latest posts (default 15), then stays strictly passive on "
            "stream_updates with zero polling loops, keeps recent posts in a cleaned SQLite "
            "ring buffer, and serves authenticated RSS 2.0 feeds for Miniflux, FreshRSS, or "
            "local LLM tools."
        ),
        "cta_gh": "View on GitHub",
        "cta_install": "Setup steps",
        "disclaimer": (
            "Connects using your own Telegram api_id and api_hash. Passive update listening lowers "
            "flood risk, yet you remain responsible for complying with Telegram's Terms of Service. "
            "Use a dedicated spare account and protect session.json."
        ),
        "nav_home": "All projects",
        "nav_ru": "Русский",
        "nav_en": "EN",
        "theme_dark": "Dark",
        "theme_light": "Light",
        "copy": "Copy",
        "copied": "Copied",
        "sec_arch": "Design choices",
        "cards": [
            (
                "Zero polling",
                "Seeds an empty channel once with up to cold_start_seed_limit latest posts (default 15, 0 disables), then stays strictly passive on grammers-client stream_updates. Never calls GetHistory in loops, avoiding aggressive scraping traffic.",
            ),
            (
                "SQLite ring buffer",
                "Bundled rusqlite in WAL mode keeps the latest N posts per channel (max_posts_per_channel) with zero external database dependencies.",
            ),
            (
                "SOCKS5 isolation",
                "Routes MTProto traffic over a dedicated SOCKS5 proxy when configured while keeping RSS HTTP strictly on loopback.",
            ),
            (
                "Hardened by default",
                "Echo-free 2FA login via rpassword, 0600 session.json, fail-closed Bearer auth on /feed/:slug, and a non-root systemd unit.",
            ),
        ],
        "sec_install": "One-time login and setup",
        "install_cmd": (
            "tg-mtproto-rss --config /etc/tg-mtproto-rss/config.toml --dry-run\n\n"
            "sudo systemd-run --pty --uid=tg-mtproto-rss --gid=tg-mtproto-rss \\\n"
            "  -p EnvironmentFile=/etc/tg-mtproto-rss/runtime.env \\\n"
            "  /usr/local/bin/tg-mtproto-rss --config /etc/tg-mtproto-rss/config.toml --login"
        ),
        "sec_faq": "Frequently asked questions",
        "faqs": [
            (
                "Does it backfill old channel history?",
                "By default an empty channel gets a one-time seed of up to 15 latest posts (cold_start_seed_limit, set 0 to disable). After the seed only live updates are recorded, with zero history polling.",
            ),
            (
                "Does it download or proxy media files?",
                "No. skip_media_only (default true) skips media-only posts without captions, and false keeps [Photo]/[Document] placeholders. strip_trailing_promo trims trailing subscribe and footer lines. RSS items carry cleaned post text and direct t.me/c/... links, so disk and bandwidth stay tiny.",
            ),
            (
                "Why is it separate from station-suite?",
                "A Rust MTProto-to-RSS bridge has a broader audience, a different Telegram ToS risk profile, and an independent grammers release cadence.",
            ),
        ],
        "footer_author": "Alexander Goncharov (websanya)",
        "footer_related": "Related project: station-suite",
        "footer_license": "MIT OR Apache-2.0",
        "feature_list": [
            "Passive MTProto update listener on grammers 0.12 (zero polling)",
            "SOCKS5 proxy support for MTProto transport",
            "Bundled SQLite WAL ring buffer per channel",
            "Echo-free 2FA login via rpassword and 0600 session file",
            "Fail-closed Bearer authentication and non-root systemd unit",
            "One-time cold-start seed for empty channels, skip_media_only and strip_trailing_promo text cleanup, /readyz probe, and scalar counters (mtproto_seeded_posts_total, mtproto_ingested_posts_total)",
        ],
        "breadcrumb_home": "websanya Open Source",
    },
    "ru": {
        "lang": "ru",
        "locale": "ru_RU",
        "alt_locale": "en_US",
        "url": RU_URL,
        "alt_url": BASE_URL,
        "md_url": f"{RU_URL}index.md",
        "og_image": f"{BASE_URL}og-image-ru.png",
        "og_alt": "tg-mtproto-rss, пассивный MTProto Telegram-to-RSS мост на Rust",
        "title": "tg-mtproto-rss | Пассивный MTProto Telegram-to-RSS мост на Rust",
        "description": "Пассивный событийный MTProto мост из закрытых Telegram-каналов в RSS 2.0 на Rust (grammers) с SOCKS5-прокси и SQLite.",
        "eyebrow": f"Rust · grammers 0.12 · v{VERSION}",
        "h1": "Пассивный MTProto-мост из закрытых Telegram-каналов в RSS",
        "lead": (
            "tg-mtproto-rss один раз наполняет пустой канал последними постами (до "
            "cold_start_seed_limit штук, по умолчанию 15), дальше строго пассивно слушает "
            "stream_updates без циклов поллинга, хранит свежие посты в очищенном кольцевом "
            "буфере SQLite и отдает защищенные RSS 2.0 ленты для Miniflux, FreshRSS или "
            "MCP-сервера."
        ),
        "cta_gh": "Открыть на GitHub",
        "cta_install": "Настройка и вход",
        "disclaimer": (
            "Подключение идет через ваши api_id и api_hash. Пассивный режим снижает риск "
            "флуд-блокировок, но ответственность за соблюдение правил Telegram остается на вас. "
            "Используйте отдельный резервный аккаунт и храните session.json закрытым."
        ),
        "nav_home": "Все проекты",
        "nav_ru": "RU",
        "nav_en": "English",
        "theme_dark": "Темная",
        "theme_light": "Светлая",
        "copy": "Копировать",
        "copied": "Скопировано",
        "sec_arch": "Архитектурные решения",
        "cards": [
            (
                "Без поллинга",
                "Один раз наполняет пустой канал постами (cold_start_seed_limit, по умолчанию 15, 0 отключает), затем строго пассивно слушает stream_updates grammers-client. Не дергает GetHistory по таймеру и не скрейпит архивы.",
            ),
            (
                "Кольцевой буфер SQLite",
                "Встроенный rusqlite в режиме WAL хранит последние N постов на каждый канал без внешней СУБД.",
            ),
            (
                "Изоляция через SOCKS5",
                "Умеет пускать MTProto-трафик через отдельный SOCKS5-прокси, оставляя HTTP-раздачу RSS строго на loopback.",
            ),
            (
                "Безопасность по умолчанию",
                "Ввод 2FA-пароля без эха (rpassword), права 0600 на session.json, fail-closed Bearer-авторизация на /feed/:slug и юнит systemd без root.",
            ),
        ],
        "sec_install": "Одноразовый вход и запуск",
        "install_cmd": (
            "tg-mtproto-rss --config /etc/tg-mtproto-rss/config.toml --dry-run\n\n"
            "sudo systemd-run --pty --uid=tg-mtproto-rss --gid=tg-mtproto-rss \\\n"
            "  -p EnvironmentFile=/etc/tg-mtproto-rss/runtime.env \\\n"
            "  /usr/local/bin/tg-mtproto-rss --config /etc/tg-mtproto-rss/config.toml --login"
        ),
        "sec_faq": "Частые вопросы",
        "faqs": [
            (
                "Выгружается ли старая история канала?",
                "По умолчанию пустой канал один раз наполняется свежими постами (до 15 штук, cold_start_seed_limit, 0 отключает). После этого в ленту попадают только живые обновления, без циклов опроса истории.",
            ),
            (
                "Скачиваются ли фото и видео?",
                "Нет. skip_media_only (по умолчанию true) пропускает посты только с медиа без текста, а false оставляет плейсхолдеры. strip_trailing_promo обрезает хвостовые строки с подписками и футерами. В RSS уходит очищенный текст и прямая ссылка t.me/c/..., поэтому база остается компактной.",
            ),
            (
                "Почему проект вынесен отдельно от station-suite?",
                "Мост полезен и вне умных колонок (для Miniflux и FreshRSS), имеет отдельный профиль рисков Telegram ToS и свой цикл обновлений grammers.",
            ),
        ],
        "footer_author": "Александр Гончаров (websanya)",
        "footer_related": "Связанный проект: station-suite",
        "footer_license": "MIT OR Apache-2.0",
        "feature_list": [
            "Пассивный прием обновлений MTProto на grammers 0.12 без поллинга",
            "Поддержка SOCKS5-прокси для MTProto-соединения",
            "Встроенный кольцевой буфер SQLite WAL по каналам",
            "Ввод 2FA-пароля без эха (rpassword) и права 0600 на session.json",
            "Fail-closed Bearer-авторизация и systemd-юнит без прав root",
            "Одноразовый cold-start seed для пустых каналов, очистка текста skip_media_only и strip_trailing_promo, проба /readyz и счетчики (mtproto_seeded_posts_total, mtproto_ingested_posts_total)",
        ],
        "breadcrumb_home": "websanya Open Source",
    },
}


def build_json_ld(lang: str) -> str:
    c = CONTENT[lang]
    is_ru = lang == "ru"
    person_name = "Александр Гончаров" if is_ru else "Alexander Goncharov"
    alt_names = (
        ["websanya", "Alexander Goncharov", "Вебсаня"]
        if is_ru
        else ["websanya", "Александр Гончаров", "Вебсаня"]
    )
    graph = {
        "@context": "https://schema.org",
        "@graph": [
            {
                "@type": "Person",
                "@id": PERSON_ID,
                "name": person_name,
                "alternateName": alt_names,
                "url": "https://websanya.ru/",
                "sameAs": PERSON_SAME_AS,
            },
            {
                "@type": "WebPage",
                "@id": f"{c['url']}#webpage",
                "url": c["url"],
                "name": c["title"],
                "description": c["description"],
                "inLanguage": lang,
                "isPartOf": {"@id": f"{ORIGIN}/#website"},
                "mainEntity": {"@id": f"{BASE_URL}#software"},
                "primaryImageOfPage": {"@type": "ImageObject", "url": c["og_image"]},
                "relatedLink": [RELATED_RU if is_ru else RELATED_EN, "https://websanya.ru/"],
                "datePublished": RELEASE_DATE,
                "dateModified": RELEASE_DATE,
            },
            {
                "@type": "BreadcrumbList",
                "@id": f"{c['url']}#breadcrumb",
                "itemListElement": [
                    {
                        "@type": "ListItem",
                        "position": 1,
                        "name": c["breadcrumb_home"],
                        "item": f"{ORIGIN}/ru/" if is_ru else f"{ORIGIN}/",
                    },
                    {
                        "@type": "ListItem",
                        "position": 2,
                        "name": REPO,
                        "item": c["url"],
                    },
                ],
            },
            {
                "@type": ["SoftwareApplication", "SoftwareSourceCode"],
                "@id": f"{BASE_URL}#software",
                "name": REPO,
                "description": c["description"],
                "url": c["url"],
                "codeRepository": GH_URL,
                "programmingLanguage": "Rust",
                "operatingSystem": "Linux (x86_64)",
                "applicationCategory": "UtilitiesApplication",
                "softwareVersion": VERSION,
                "datePublished": RELEASE_DATE,
                "dateModified": RELEASE_DATE,
                "license": "https://opensource.org/licenses/MIT",
                "downloadUrl": f"{GH_URL}/releases",
                "installUrl": f"{c['url']}#install",
                "softwareRequirements": "Linux with systemd and Telegram API credentials (api_id, api_hash)",
                "softwareHelp": f"{GH_URL}/blob/main/README.md",
                "featureList": c["feature_list"],
                "author": {"@id": PERSON_ID},
                "offers": {"@type": "Offer", "price": "0", "priceCurrency": "USD"},
            },
        ],
    }
    raw = json.dumps(graph, ensure_ascii=False, separators=(",", ":"))
    return raw.replace("</", "<\\/")


def render_html(lang: str) -> str:
    c = CONTENT[lang]
    is_ru = lang == "ru"
    base = "../" if is_ru else ""
    t = nbsp_ru if is_ru else (lambda s: s)

    cards_html = "\n".join(
        f'        <article class="card">\n'
        f"          <h3>{html.escape(name)}</h3>\n"
        f"          <p>{html.escape(t(desc))}</p>\n"
        f"        </article>"
        for name, desc in c["cards"]
    )
    faqs_html = "\n".join(
        f"        <details>\n"
        f"          <summary>{html.escape(t(q))}</summary>\n"
        f"          <p>{html.escape(t(a))}</p>\n"
        f"        </details>"
        for q, a in c["faqs"]
    )

    en_link = (
        f'<a class="pill" href="../" hreflang="en" lang="en">{html.escape(c["nav_en"])}</a>'
        if is_ru
        else f'<a class="pill" href="./" hreflang="en" lang="en" aria-current="page">{html.escape(c["nav_en"])}</a>'
    )
    ru_link = (
        f'<a class="pill" href="./" hreflang="ru" lang="ru" aria-current="page">{html.escape(c["nav_ru"])}</a>'
        if is_ru
        else f'<a class="pill" href="ru/" hreflang="ru" lang="ru">{html.escape(c["nav_ru"])}</a>'
    )
    hub_href = f"{ORIGIN}/ru/" if is_ru else f"{ORIGIN}/"
    related_href = RELATED_RU if is_ru else RELATED_EN
    html_attr = ' data-asset-base="../"' if is_ru else ""

    return f"""<!DOCTYPE html>
<html lang="{lang}"{html_attr}>
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <meta http-equiv="Content-Security-Policy" content="{CSP}">
  <meta name="color-scheme" content="light dark">
  <meta id="meta-theme-color" name="theme-color" content="#0d1016">
  <script src="{base}theme-init.js"></script>
  <title>{html.escape(c["title"])}</title>
  <meta name="description" content="{html.escape(c["description"])}">
  <link rel="canonical" href="{c["url"]}">
  <link rel="alternate" hreflang="en" href="{BASE_URL}">
  <link rel="alternate" hreflang="ru" href="{RU_URL}">
  <link rel="alternate" hreflang="x-default" href="{BASE_URL}">
  <link rel="alternate" type="text/markdown" href="{c["md_url"]}">
  <link rel="me" href="https://websanya.ru/">
  <link rel="icon" href="{base}favicon.ico" sizes="32x32">
  <link rel="icon" type="image/png" sizes="48x48" href="{base}favicon-48x48.png">
  <link rel="icon" type="image/svg+xml" href="{base}favicon.svg" sizes="any">
  <link rel="apple-touch-icon" sizes="180x180" href="{base}apple-touch-icon.png">
  <link rel="manifest" href="{base}site.webmanifest">
  <meta property="og:type" content="website">
  <meta property="og:site_name" content="websanya Open Source">
  <meta property="og:locale" content="{c["locale"]}">
  <meta property="og:locale:alternate" content="{c["alt_locale"]}">
  <meta property="og:title" content="{html.escape(c["title"])}">
  <meta property="og:description" content="{html.escape(c["description"])}">
  <meta property="og:url" content="{c["url"]}">
  <meta property="og:image" content="{c["og_image"]}">
  <meta property="og:image:type" content="image/png">
  <meta property="og:image:width" content="1200">
  <meta property="og:image:height" content="630">
  <meta property="og:image:alt" content="{html.escape(c["og_alt"])}">
  <meta name="twitter:card" content="summary_large_image">
  <meta name="twitter:title" content="{html.escape(c["title"])}">
  <meta name="twitter:description" content="{html.escape(c["description"])}">
  <meta name="twitter:image" content="{c["og_image"]}">
  <meta name="twitter:image:alt" content="{html.escape(c["og_alt"])}">
  <link rel="stylesheet" href="{base}styles.css">
  <script type="application/ld+json">{build_json_ld(lang)}</script>
</head>
<body>
  <div class="wrap">
    <header class="topbar">
      <a class="brand" href="{c["url"]}">
        <img src="{base}favicon.svg" alt="" width="24" height="24">
        <span>{REPO}</span>
      </a>
      <nav class="nav-controls" aria-label="Navigation">
        <a class="pill" href="{hub_href}">{html.escape(c["nav_home"])}</a>
        {en_link}
        {ru_link}
        <button id="theme-toggle" class="pill" type="button" data-label-dark="{html.escape(c["theme_dark"])}" data-label-light="{html.escape(c["theme_light"])}">{html.escape(c["theme_dark"])}</button>
      </nav>
    </header>

    <main>
      <div class="hero">
        <span class="eyebrow">{html.escape(c["eyebrow"])}</span>
        <h1>{html.escape(t(c["h1"]))}</h1>
        <p class="lead">{html.escape(t(c["lead"]))}</p>
        <div class="cta-row">
          <a class="btn primary" href="{GH_URL}">{html.escape(c["cta_gh"])}</a>
          <a class="btn" href="#install">{html.escape(c["cta_install"])}</a>
        </div>
        <p class="disclaimer">{html.escape(t(c["disclaimer"]))}</p>
      </div>

      <section aria-labelledby="sec-arch">
        <h2 id="sec-arch">{html.escape(c["sec_arch"])}</h2>
        <div class="grid">
{cards_html}
        </div>
      </section>

      <section id="install" aria-labelledby="sec-install">
        <h2 id="sec-install">{html.escape(c["sec_install"])}</h2>
        <div class="code-block">
          <button class="copy-btn" type="button" data-copy="{html.escape(c["copy"])}" data-copied="{html.escape(c["copied"])}">{html.escape(c["copy"])}</button>
          <pre><code>{html.escape(c["install_cmd"])}</code></pre>
        </div>
      </section>

      <section class="faq" aria-labelledby="sec-faq">
        <h2 id="sec-faq">{html.escape(c["sec_faq"])}</h2>
{faqs_html}
      </section>
    </main>

    <footer>
      <span><a href="https://websanya.ru/">{html.escape(c["footer_author"])}</a> · {html.escape(c["footer_license"])}</span>
      <span><a href="{related_href}">{html.escape(c["footer_related"])}</a> · <a href="{BASE_URL}llms.txt">llms.txt</a></span>
    </footer>
  </div>
  <script src="{base}app.js" defer></script>
</body>
</html>
"""


def render_404() -> str:
    return f"""<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <meta name="robots" content="noindex">
  <meta http-equiv="Content-Security-Policy" content="{CSP}">
  <meta name="color-scheme" content="light dark">
  <meta id="meta-theme-color" name="theme-color" content="#0d1016">
  <script src="/{REPO}/theme-init.js"></script>
  <title>404 | {REPO}</title>
  <link rel="stylesheet" href="/{REPO}/styles.css">
</head>
<body>
  <div class="wrap">
    <main class="hero">
      <h1>404</h1>
      <p class="lead">Page not found.</p>
      <div class="cta-row">
        <a class="btn primary" href="/{REPO}/">English home</a>
        <a class="btn" href="/{REPO}/ru/">Русская версия</a>
      </div>
    </main>
  </div>
</body>
</html>
"""


def render_sitemap() -> str:
    return f"""<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9"
        xmlns:xhtml="http://www.w3.org/1999/xhtml">
  <url>
    <loc>{BASE_URL}</loc>
    <lastmod>{RELEASE_DATE}</lastmod>
    <xhtml:link rel="alternate" hreflang="en" href="{BASE_URL}"/>
    <xhtml:link rel="alternate" hreflang="ru" href="{RU_URL}"/>
    <xhtml:link rel="alternate" hreflang="x-default" href="{BASE_URL}"/>
  </url>
  <url>
    <loc>{RU_URL}</loc>
    <lastmod>{RELEASE_DATE}</lastmod>
    <xhtml:link rel="alternate" hreflang="en" href="{BASE_URL}"/>
    <xhtml:link rel="alternate" hreflang="ru" href="{RU_URL}"/>
    <xhtml:link rel="alternate" hreflang="x-default" href="{BASE_URL}"/>
  </url>
</urlset>
"""


def render_llms() -> str:
    return f"""# {REPO}

> Passive, event-driven MTProto Telegram-to-RSS 2.0 bridge written in Rust on grammers 0.12 by Alexander Goncharov (websanya). Gives an empty channel a one-time bounded seed (cold_start_seed_limit, default 15), then stays strictly passive on stream_updates with zero polling loops, stores posts in a bundled SQLite WAL ring buffer, supports SOCKS5 proxies, and serves Bearer-authenticated RSS feeds.

### Scope and non-goals
- Strictly passive MTProto client; an empty channel gets one bounded seed pass (default 15), then no GetHistory scraping or polling loops.
- Text cleanup via skip_media_only (default true) and strip_trailing_promo; readiness via /readyz plus scalar counters mtproto_seeded_posts_total and mtproto_ingested_posts_total.
- No media file proxying or downloads.
- Requires your own Telegram api_id and api_hash; users are responsible for Telegram Terms of Service compliance.
- Release version `{VERSION}`, last updated `{RELEASE_DATE}`.

## Project pages
- [tg-mtproto-rss landing (EN)]({BASE_URL}): Overview, security posture, setup steps, and FAQ
- [tg-mtproto-rss landing (RU)]({RU_URL}): Russian landing page and setup steps
- [Markdown mirror (EN)]({BASE_URL}index.md): Plain Markdown mirror of the English page
- [Markdown mirror (RU)]({RU_URL}index.md): Plain Markdown mirror of the Russian page

## Source and releases
- [GitHub repository]({GH_URL}): Standalone Rust crate, config example, and hardened systemd unit
- [Releases and SBOM]({GH_URL}/releases): Prebuilt Linux x86_64 binaries with CycloneDX SBOM and SLSA provenance
- [Security policy]({GH_URL}/blob/main/SECURITY.md): Security model and vulnerability reporting

## Related projects
- [station-suite]({RELATED_EN}): Rust hardware daemon and MCP companion server for rooted Linux smart speakers
- [station-suite llms.txt]({RELATED_EN}llms.txt): Facts and scope for station-suite
- [websanya Open Source Hub]({ORIGIN}/): Catalog of open-source projects by Alexander Goncharov
- [Author llms.txt](https://websanya.ru/llms.txt): Canonical author profile
"""


def render_md(lang: str) -> str:
    c = CONTENT[lang]
    lines = [
        f"# {REPO}",
        "",
        c["lead"],
        "",
        c["disclaimer"],
        "",
        f"## {c['sec_arch']}",
        "",
    ]
    for name, desc in c["cards"]:
        lines.append(f"- {name}. {desc}")
    lines += [
        "",
        f"## {c['sec_install']}",
        "",
        "```bash",
        c["install_cmd"],
        "```",
        "",
        f"## {c['sec_faq']}",
        "",
    ]
    for q, a in c["faqs"]:
        lines.append(f"### {q}")
        lines.append("")
        lines.append(a)
        lines.append("")
    lines.append(f"Source: {GH_URL}")
    lines.append("")
    return "\n".join(lines)


def render_manifest() -> str:
    data = {
        "name": REPO,
        "short_name": REPO,
        "start_url": BASE_URL,
        "display": "standalone",
        "background_color": "#0d1016",
        "theme_color": "#0d1016",
        "icons": [
            {"src": "icon-192.png", "sizes": "192x192", "type": "image/png"},
            {"src": "icon-512.png", "sizes": "512x512", "type": "image/png"},
        ],
    }
    return json.dumps(data, indent=2) + "\n"


def check_changelog() -> None:
    text = CHANGELOG.read_text(encoding="utf-8")
    expected = f"## [{VERSION}] - {RELEASE_DATE}"
    if expected not in text:
        raise SystemExit(f"CHANGELOG.md missing expected header: {expected}")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true", help="Fail if generated files differ")
    args = parser.parse_args()

    check_changelog()

    outputs = {
        SITE / "index.html": render_html("en"),
        SITE / "ru" / "index.html": render_html("ru"),
        SITE / "404.html": render_404(),
        SITE / "sitemap.xml": render_sitemap(),
        SITE / "llms.txt": render_llms(),
        SITE / "index.md": render_md("en"),
        SITE / "ru" / "index.md": render_md("ru"),
        SITE / "site.webmanifest": render_manifest(),
    }

    mismatches = []
    for path, content in outputs.items():
        if "\u202f" in content:
            raise SystemExit(f"Forbidden U+202F found in {path}")
        if args.check:
            if not path.exists() or path.read_text(encoding="utf-8") != content:
                mismatches.append(str(path.relative_to(ROOT)))
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(content, encoding="utf-8")

    if mismatches:
        print("Out-of-date generated files:", ", ".join(mismatches), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
