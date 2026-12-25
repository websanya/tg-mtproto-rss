//! SQLite-backed post store + RSS 2.0 rendering for `tg-mtproto-rss`.

use std::collections::HashMap;

use jiff::fmt::rfc2822;
use jiff::tz::TimeZone;
use jiff::Timestamp;
use rusqlite::Connection;

/// One channel message rendered as an RSS item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Post {
    pub channel_id: i64,
    pub msg_id: i64,
    pub grouped_id: Option<i64>,
    pub title: String,
    pub body: String,
    /// RFC 3339 timestamp (as delivered by `msg.date()`).
    pub published_at: String,
    pub link: String,
}

pub struct Store {
    conn: Connection,
}

const MAX_TITLE_CHARS: usize = 120;

impl Store {
    pub fn open(path: &str) -> Result<Self, rusqlite::Error> {
        let conn = Connection::open(path)?;
        let store = Self::configure(conn)?;
        store.init_schema()?;
        Ok(store)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self, rusqlite::Error> {
        let conn = Connection::open_in_memory()?;
        let store = Self::configure(conn)?;
        store.init_schema()?;
        Ok(store)
    }

    fn configure(conn: Connection) -> Result<Store, rusqlite::Error> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "busy_timeout", 5_000_i64)?;
        Ok(Store { conn })
    }

    fn init_schema(&self) -> Result<(), rusqlite::Error> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS posts (
                 channel_id   INTEGER NOT NULL,
                 msg_id       INTEGER NOT NULL,
                 grouped_id   INTEGER,
                 title        TEXT    NOT NULL,
                 body         TEXT    NOT NULL,
                 published_at TEXT    NOT NULL,
                 link         TEXT    NOT NULL,
                 UNIQUE(channel_id, msg_id)
             );
             CREATE INDEX IF NOT EXISTS idx_posts_channel_msg
                 ON posts(channel_id, msg_id DESC);",
        )?;
        // Backward-compatible migration for existing DBs created before `grouped_id`.
        let has_grouped: bool = self
            .conn
            .prepare("PRAGMA table_info(posts)")?
            .query_map([], |row| row.get::<_, String>(1))?
            .filter_map(Result::ok)
            .any(|name| name == "grouped_id");
        if !has_grouped {
            self.conn
                .execute("ALTER TABLE posts ADD COLUMN grouped_id INTEGER", [])?;
        }
        self.conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_posts_channel_group
                 ON posts(channel_id, grouped_id)
                 WHERE grouped_id IS NOT NULL",
            [],
        )?;
        Ok(())
    }

    /// Insert-or-update an individual message row (preserving each album item separately
    /// so edits and out-of-order `catch_up` remain lossless), then prune raw rows.
    pub fn insert_post(&self, post: &Post, max_keep: usize) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "INSERT INTO posts (channel_id, msg_id, grouped_id, title, body, published_at, link)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(channel_id, msg_id) DO UPDATE SET
                 grouped_id   = COALESCE(excluded.grouped_id, posts.grouped_id),
                 title        = excluded.title,
                 body         = excluded.body,
                 published_at = excluded.published_at,
                 link         = excluded.link",
            (
                &post.channel_id,
                &post.msg_id,
                &post.grouped_id,
                &post.title,
                &post.body,
                &post.published_at,
                &post.link,
            ),
        )?;
        // Keep extra headroom for multi-item albums so pruning never drops visible items early.
        let raw_keep = max_keep.saturating_mul(4).max(max_keep) as i64;
        self.conn.execute(
            "DELETE FROM posts
             WHERE channel_id = ?1
               AND msg_id NOT IN (
                   SELECT msg_id FROM posts
                   WHERE channel_id = ?1
                   ORDER BY msg_id DESC
                   LIMIT ?2
               )",
            (post.channel_id, raw_keep),
        )?;
        Ok(())
    }

    /// Number of raw rows stored for one channel. Used to gate the cold-start seed:
    /// history is fetched only while the count is zero.
    pub fn count_posts(&self, channel_id: i64) -> Result<usize, rusqlite::Error> {
        // COUNT(*) is always non-negative, so the i64 -> usize cast is safe.
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM posts WHERE channel_id = ?1",
            [channel_id],
            |row| row.get(0),
        )?;
        Ok(count as usize)
    }

    /// Return up to `limit` logical posts (newest first), merging album items that share
    /// `(channel_id, grouped_id)` on read under the earliest `msg_id` so `<guid>` stays stable.
    pub fn list_posts(&self, channel_id: i64, limit: i64) -> Result<Vec<Post>, rusqlite::Error> {
        let raw_limit = limit.saturating_mul(4).max(limit);
        let mut stmt = self.conn.prepare(
            "SELECT channel_id, msg_id, grouped_id, title, body, published_at, link
             FROM (
                 SELECT channel_id, msg_id, grouped_id, title, body, published_at, link
                 FROM posts
                 WHERE channel_id = ?1
                 ORDER BY msg_id DESC
                 LIMIT ?2
             )
             ORDER BY msg_id ASC",
        )?;
        let rows: Vec<Post> = stmt
            .query_map((channel_id, raw_limit), |row| {
                Ok(Post {
                    channel_id: row.get(0)?,
                    msg_id: row.get(1)?,
                    grouped_id: row.get(2)?,
                    title: row.get(3)?,
                    body: row.get(4)?,
                    published_at: row.get(5)?,
                    link: row.get(6)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut merged: Vec<Post> = Vec::with_capacity(rows.len());
        let mut group_idx: HashMap<i64, usize> = HashMap::new();

        for row in rows {
            if let Some(gid) = row.grouped_id {
                if let Some(&idx) = group_idx.get(&gid) {
                    let target = &mut merged[idx];
                    if (target.title.trim().is_empty() || target.title.starts_with('['))
                        && !row.title.trim().is_empty()
                        && !row.title.starts_with('[')
                    {
                        target.title = row.title;
                    }
                    if !row.body.trim().is_empty() && !target.body.contains(&row.body) {
                        if target.body.trim().is_empty() {
                            target.body = row.body;
                        } else {
                            target.body.push_str("<br/>\n");
                            target.body.push_str(&row.body);
                        }
                    }
                    continue;
                }
                group_idx.insert(gid, merged.len());
            }
            merged.push(row);
        }

        merged.sort_by_key(|a| std::cmp::Reverse(a.msg_id));
        if limit >= 0 {
            merged.truncate(limit as usize);
        }
        Ok(merged)
    }
}

/// First non-empty line of `body`, trimmed, truncated to <= 120 chars at a
/// char boundary (UTF-8 safe by construction via `chars().take`).
pub fn derive_title(body: &str) -> String {
    let first = body
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    first.chars().take(MAX_TITLE_CHARS).collect()
}

/// Trailing service lines that may be cut off the very end of a post without
/// touching the news body: subscribe words, bare invite links, or the channel
/// title itself.
const SUBSCRIBE_WORDS: &[&str] = &["подписаться", "подпишись", "подписка"];

/// True when the string contains only separator noise (colon, arrow, emoji,
/// punctuation, spaces): no letters and no digits.
fn is_noise_only(s: &str) -> bool {
    s.chars().all(|c| !c.is_alphanumeric())
}

/// True when `s` (lowercased, trimmed) is a bare t.me invite link:
/// `t.me/+...`, `http://t.me/+...` or `https://t.me/+...`.
fn is_invite_link(s: &str) -> bool {
    let rest = if let Some(r) = s.strip_prefix("https://t.me/") {
        r
    } else if let Some(r) = s.strip_prefix("http://t.me/") {
        r
    } else if let Some(r) = s.strip_prefix("t.me/") {
        r
    } else {
        return false;
    };
    rest.starts_with('+')
}

/// True when the text following a subscribe word contains only allowed
/// separators (colon, arrow, emoji, spaces) and at most one t.me invite link
/// (optionally with an `https://` / `http://` scheme) that runs to the end of
/// the line.
fn suffix_allowed(after: &str) -> bool {
    let s = after.trim();
    if s.is_empty() {
        return true;
    }
    if let Some(idx) = s.find("t.me/+") {
        let before = s[..idx].trim();
        if !before.is_empty() {
            // Optional scheme glued in front of the link.
            let before = before
                .strip_suffix("https://")
                .or_else(|| before.strip_suffix("http://"))
                .unwrap_or(before);
            let before = before.trim();
            if !before.is_empty() && !is_noise_only(before) {
                return false;
            }
        }
        // The invite link must run to the end of the line (no trailing text).
        let link = &s[idx..];
        return !link.contains(' ') && !link.contains('\t');
    }
    is_noise_only(s)
}

/// True when a single (trimmed) line is a trailing service line: blank, the
/// channel title, a bare invite link, or a subscribe word with only allowed
/// separators after it.
fn is_service_line(line: &str, title_lc: &str) -> bool {
    let t = line.trim();
    if t.is_empty() {
        return true;
    }
    let lower = t.to_lowercase();
    if !title_lc.is_empty() && lower == title_lc {
        return true;
    }
    if is_invite_link(&lower) {
        return true;
    }
    SUBSCRIBE_WORDS.iter().any(|word| {
        lower
            .strip_prefix(word)
            .map(suffix_allowed)
            .unwrap_or(false)
    })
}

/// Strip trailing empty/service lines from the very end of a post: blank
/// lines and lines that are only a subscribe call ("подписаться" and friends),
/// a bare t.me invite link, or the channel title. The news body and links
/// inside it are never touched, and `\r\n` bytes in the kept prefix stay intact
/// so UTF-16 entity offsets remain exact. When everything was a service line
/// the result is empty (the caller then treats the message as empty).
pub fn strip_trailing_promo(text: &str, channel_title: &str) -> String {
    let title_lc = channel_title.trim().to_lowercase();
    let mut end = text.len();
    while end > 0 {
        let prefix = &text[..end];
        let (line_start, line) = match prefix.rfind('\n') {
            Some(nl) => (nl + 1, &prefix[nl + 1..]),
            None => (0, prefix),
        };
        if is_service_line(line.trim_end_matches('\r'), &title_lc) {
            if line_start == 0 {
                return String::new();
            }
            // Drop the trailing '\n' (and preceding '\r' if CRLF).
            end = line_start - 1;
            if end > 0 && text.as_bytes()[end - 1] == b'\r' {
                end -= 1;
            }
        } else {
            break;
        }
    }
    text[..end].to_string()
}

/// Outcome of the post text hygiene policy for one message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextPlan {
    /// Keep the post; this text is the source for title and body.
    Keep(String),
    /// Media-only message without caption: kept only when `skip_media_only`
    /// is disabled (rendered as a bare media placeholder).
    MediaStub,
    /// Nothing to store.
    Drop,
}

/// Pure post text filter: strips trailing promo lines via `strip_trailing_promo`
/// and applies the `skip_media_only` policy. `has_media` tells whether the
/// message carries a media attachment.
pub fn plan_message_text(
    raw_text: &str,
    channel_title: &str,
    has_media: bool,
    skip_media_only: bool,
) -> TextPlan {
    let stripped = strip_trailing_promo(raw_text, channel_title);
    if !stripped.trim().is_empty() {
        return TextPlan::Keep(stripped);
    }
    if has_media && !skip_media_only {
        return TextPlan::MediaStub;
    }
    TextPlan::Drop
}

/// Escape XML special chars; strip ASCII control chars except `\n`, `\r`, `\t`.
pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if (c as u32) < 0x20 && c != '\n' && c != '\r' && c != '\t' {
            continue;
        }
        if c == '\u{FFFE}' || c == '\u{FFFF}' {
            continue;
        }
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

fn rfc2822_from_rfc3339(iso: &str) -> String {
    iso.parse::<Timestamp>()
        .and_then(|ts| rfc2822::to_string(&ts.to_zoned_datetime(TimeZone::UTC)))
        .unwrap_or_else(|_| iso.to_string())
}

/// Render a valid RSS 2.0 feed for one channel.
pub fn render_rss_xml(feed_title: &str, channel_id: i64, posts: &[Post]) -> String {
    let mut out = String::with_capacity(512 + posts.len() * 512);
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str("<rss version=\"2.0\">\n  <channel>\n");
    out.push_str(&format!("    <title>{}</title>\n", xml_escape(feed_title)));
    out.push_str(&format!(
        "    <description>{}</description>\n",
        xml_escape(&format!(
            "Telegram channel {} - passive MTProto RSS bridge",
            channel_id
        ))
    ));
    out.push_str(&format!(
        "    <link>https://t.me/c/{}/</link>\n",
        channel_id
    ));
    for post in posts {
        let pub_date = rfc2822_from_rfc3339(&post.published_at);
        out.push_str("    <item>\n");
        out.push_str(&format!(
            "      <title>{}</title>\n",
            xml_escape(&post.title)
        ));
        out.push_str(&format!("      <link>{}</link>\n", xml_escape(&post.link)));
        out.push_str(&format!(
            "      <guid isPermaLink=\"false\">tg:{}:{}</guid>\n",
            post.channel_id, post.msg_id
        ));
        out.push_str(&format!(
            "      <pubDate>{}</pubDate>\n",
            xml_escape(&pub_date)
        ));
        out.push_str(&format!(
            "      <description>{}</description>\n",
            xml_escape(&post.body)
        ));
        out.push_str("    </item>\n");
    }
    out.push_str("  </channel>\n</rss>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(channel_id: i64, msg_id: i64, body: &str) -> Post {
        Post {
            channel_id,
            msg_id,
            grouped_id: None,
            title: derive_title(body),
            body: body.to_string(),
            published_at: "2024-01-02T03:04:05+00:00".to_string(),
            link: format!("https://t.me/c/{}/{}", channel_id, msg_id),
        }
    }

    #[test]
    fn ring_buffer_pruning_keeps_latest() {
        let store = Store::open_in_memory().unwrap();
        for id in 1..=20 {
            store
                .insert_post(&sample(-100, id, &format!("msg {id}")), 3)
                .unwrap();
        }
        let posts = store.list_posts(-100, 3).unwrap();
        assert_eq!(posts.len(), 3);
        assert_eq!(posts[0].msg_id, 20);
        assert_eq!(posts[1].msg_id, 19);
        assert_eq!(posts[2].msg_id, 18);
    }

    #[test]
    fn pruning_is_per_channel() {
        let store = Store::open_in_memory().unwrap();
        for id in 1..=12 {
            store.insert_post(&sample(1, id, "a"), 2).unwrap();
            store.insert_post(&sample(2, id, "b"), 2).unwrap();
        }
        assert_eq!(store.list_posts(1, 2).unwrap().len(), 2);
        assert_eq!(store.list_posts(2, 2).unwrap().len(), 2);
    }

    #[test]
    fn dedup_on_channel_msg_id() {
        let store = Store::open_in_memory().unwrap();
        store.insert_post(&sample(7, 1, "first"), 50).unwrap();
        store.insert_post(&sample(7, 1, "second body"), 50).unwrap();
        let posts = store.list_posts(7, 10).unwrap();
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].body, "second body");
    }

    #[test]
    fn album_items_merge_on_read_and_survive_edits_and_out_of_order() {
        let store = Store::open_in_memory().unwrap();
        // Insert out-of-order: second album photo arrives before the first.
        let mut p2 = sample(7, 11, "[Photo]");
        p2.grouped_id = Some(999);
        let mut p1 = sample(7, 10, "Album caption");
        p1.grouped_id = Some(999);
        store.insert_post(&p2, 50).unwrap();
        store.insert_post(&p1, 50).unwrap();

        let posts = store.list_posts(7, 10).unwrap();
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].msg_id, 10);
        assert_eq!(posts[0].title, "Album caption");
        assert!(posts[0].body.contains("Album caption"));
        assert!(posts[0].body.contains("[Photo]"));

        // Edit the first album item: second item must still be present and not duplicated.
        let mut p1_edited = sample(7, 10, "Updated caption");
        p1_edited.grouped_id = Some(999);
        store.insert_post(&p1_edited, 50).unwrap();

        let posts = store.list_posts(7, 10).unwrap();
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].msg_id, 10);
        assert_eq!(posts[0].title, "Updated caption");
        assert!(posts[0].body.contains("Updated caption"));
        assert!(posts[0].body.contains("[Photo]"));
        assert!(!posts[0].body.contains("Album caption"));
    }

    #[test]
    fn count_posts_counts_rows_per_channel() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(store.count_posts(5).unwrap(), 0);
        store.insert_post(&sample(5, 1, "a"), 50).unwrap();
        store.insert_post(&sample(5, 2, "b"), 50).unwrap();
        store.insert_post(&sample(6, 1, "c"), 50).unwrap();
        assert_eq!(store.count_posts(5).unwrap(), 2);
        assert_eq!(store.count_posts(6).unwrap(), 1);
        assert_eq!(store.count_posts(7).unwrap(), 0);
    }

    #[test]
    fn strip_trailing_promo_removes_subscribe_word_tails() {
        assert_eq!(
            strip_trailing_promo("Новость дня\n\nПодписаться", "Мой канал"),
            "Новость дня"
        );
        assert_eq!(strip_trailing_promo("X\nПОДПИСАТЬСЯ:", "Канал"), "X");
        assert_eq!(strip_trailing_promo("X\nподпишись 👉", "Канал"), "X");
        assert_eq!(strip_trailing_promo("X\nподписка -> t.me/+z", "Канал"), "X");
        assert_eq!(
            strip_trailing_promo("X\nПодписаться: https://t.me/+abc", "Канал"),
            "X"
        );
    }

    #[test]
    fn strip_trailing_promo_removes_invite_link_and_title_tails() {
        assert_eq!(
            strip_trailing_promo("Новость\nhttps://t.me/+abc", "Канал"),
            "Новость"
        );
        assert_eq!(
            strip_trailing_promo("Новость\nt.me/+abc", "Канал"),
            "Новость"
        );
        assert_eq!(
            strip_trailing_promo("Тело поста\nМой Канал", "мой канал"),
            "Тело поста"
        );
    }

    #[test]
    fn strip_trailing_promo_keeps_body_and_inner_links() {
        let text = "Текст новости https://example.com/news\nВторая строка со ссылкой t.me/plus\nПодписаться";
        assert_eq!(
            strip_trailing_promo(text, "Канал"),
            "Текст новости https://example.com/news\nВторая строка со ссылкой t.me/plus"
        );
    }

    #[test]
    fn strip_trailing_promo_full_strip_gives_empty() {
        assert_eq!(strip_trailing_promo("Подписаться", "Канал"), "");
        assert_eq!(strip_trailing_promo("\n\n  \n", "Канал"), "");
        assert_eq!(strip_trailing_promo("", "Канал"), "");
    }

    #[test]
    fn strip_trailing_promo_preserves_crlf_prefix() {
        let raw = "Первая строка\r\nВторая строка\r\nПодписаться\r\n";
        assert_eq!(
            strip_trailing_promo(raw, "Канал"),
            "Первая строка\r\nВторая строка"
        );
    }

    #[test]
    fn strip_trailing_promo_does_not_eat_promo_like_words_in_body() {
        // A middle line that merely contains a subscribe word is kept.
        let text = "Кто хочет подпишись там\nНовость\nПодписаться";
        assert_eq!(
            strip_trailing_promo(text, "Канал"),
            "Кто хочет подпишись там\nНовость"
        );
    }

    #[test]
    fn plan_message_text_applies_skip_media_only() {
        // Text survives the promo strip -> Keep.
        assert_eq!(
            plan_message_text("Новость\nПодписаться", "Канал", false, true),
            TextPlan::Keep("Новость".to_string())
        );
        // Media-only stub is dropped when skip_media_only is on...
        assert_eq!(plan_message_text("", "Канал", true, true), TextPlan::Drop);
        // ...and kept (as a bare stub) when it is off.
        assert_eq!(
            plan_message_text("", "Канал", true, false),
            TextPlan::MediaStub
        );
        // No text and no media -> always Drop.
        assert_eq!(plan_message_text("", "Канал", false, true), TextPlan::Drop);
        assert_eq!(plan_message_text("", "Канал", false, false), TextPlan::Drop);
        // Promo-only text with media: Drop with skip on, MediaStub with skip off.
        assert_eq!(
            plan_message_text("Подписаться", "Канал", true, true),
            TextPlan::Drop
        );
        assert_eq!(
            plan_message_text("Подписаться", "Канал", true, false),
            TextPlan::MediaStub
        );
    }

    #[test]
    fn xml_escape_specials_and_control_chars() {
        assert_eq!(
            xml_escape("<script>&\"'"),
            "&lt;script&gt;&amp;&quot;&apos;"
        );
        assert_eq!(xml_escape("a\u{1}b\nc\rd\te"), "ab\nc\rd\te");
    }

    #[test]
    fn derive_title_trims_and_takes_first_line() {
        assert_eq!(
            derive_title("\n\n  hello   world  \nsecond"),
            "hello   world"
        );
        assert_eq!(derive_title(""), "");
        assert_eq!(derive_title("   \n   \nonly"), "only");
    }

    #[test]
    fn derive_title_utf8_safe_truncation() {
        let title = derive_title(&"Я".repeat(200));
        assert_eq!(title.chars().count(), MAX_TITLE_CHARS);
        assert!(title.chars().all(|c| c == 'Я'));
    }

    #[test]
    fn rss_xml_structure_and_pubdate() {
        let posts = vec![sample(42, 5, "hello & welcome")];
        let xml = render_rss_xml("My Feed", 42, &posts);
        assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
        assert!(xml.contains("<title>My Feed</title>"));
        assert!(xml.contains("<guid isPermaLink=\"false\">tg:42:5</guid>"));
        assert!(xml.contains("<pubDate>Tue, 2 Jan 2024 03:04:05 +0000</pubDate>"));
        assert!(xml.contains("hello &amp; welcome"));
        assert!(xml.trim_end().ends_with("</rss>"));
    }
}
