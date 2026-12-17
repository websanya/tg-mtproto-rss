//! SQLite-backed post store + RSS 2.0 rendering for `tg-mtproto-rss`.

use jiff::fmt::rfc2822;
use jiff::tz::TimeZone;
use jiff::Timestamp;
use rusqlite::Connection;

/// One channel message rendered as an RSS item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Post {
    pub channel_id: i64,
    pub msg_id: i64,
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
                 title        TEXT    NOT NULL,
                 body         TEXT    NOT NULL,
                 published_at TEXT    NOT NULL,
                 link         TEXT    NOT NULL,
                 UNIQUE(channel_id, msg_id)
             );
             CREATE INDEX IF NOT EXISTS idx_posts_channel_msg
                 ON posts(channel_id, msg_id DESC);",
        )?;
        Ok(())
    }

    /// Insert-or-replace a post, then prune the channel down to its latest
    /// `max_keep` messages (ring-buffer semantics keyed on `msg_id DESC`).
    pub fn insert_post(&self, post: &Post, max_keep: usize) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "INSERT INTO posts (channel_id, msg_id, title, body, published_at, link)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(channel_id, msg_id) DO UPDATE SET
                 title        = excluded.title,
                 body         = excluded.body,
                 published_at = excluded.published_at,
                 link         = excluded.link",
            (
                &post.channel_id,
                &post.msg_id,
                &post.title,
                &post.body,
                &post.published_at,
                &post.link,
            ),
        )?;
        self.conn.execute(
            "DELETE FROM posts
             WHERE channel_id = ?1
               AND msg_id NOT IN (
                   SELECT msg_id FROM posts
                   WHERE channel_id = ?1
                   ORDER BY msg_id DESC
                   LIMIT ?2
               )",
            (post.channel_id, max_keep as i64),
        )?;
        Ok(())
    }

    pub fn list_posts(&self, channel_id: i64, limit: i64) -> Result<Vec<Post>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT channel_id, msg_id, title, body, published_at, link
             FROM posts
             WHERE channel_id = ?1
             ORDER BY msg_id DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map((channel_id, limit), |row| {
            Ok(Post {
                channel_id: row.get(0)?,
                msg_id: row.get(1)?,
                title: row.get(2)?,
                body: row.get(3)?,
                published_at: row.get(4)?,
                link: row.get(5)?,
            })
        })?;
        rows.collect()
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
        .and_then(|ts| rfc2822::to_string(&ts.to_zoned(TimeZone::UTC)))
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
            title: derive_title(body),
            body: body.to_string(),
            published_at: "2024-01-02T03:04:05+00:00".to_string(),
            link: format!("https://t.me/c/{}/{}", channel_id, msg_id),
        }
    }

    #[test]
    fn ring_buffer_pruning_keeps_latest() {
        let store = Store::open_in_memory().unwrap();
        for id in 1..=10 {
            store
                .insert_post(&sample(-100, id, &format!("msg {id}")), 3)
                .unwrap();
        }
        let posts = store.list_posts(-100, 100).unwrap();
        assert_eq!(posts.len(), 3);
        assert_eq!(posts[0].msg_id, 10);
        assert_eq!(posts[1].msg_id, 9);
        assert_eq!(posts[2].msg_id, 8);
    }

    #[test]
    fn pruning_is_per_channel() {
        let store = Store::open_in_memory().unwrap();
        for id in 1..=5 {
            store.insert_post(&sample(1, id, "a"), 2).unwrap();
            store.insert_post(&sample(2, id, "b"), 2).unwrap();
        }
        assert_eq!(store.list_posts(1, 100).unwrap().len(), 2);
        assert_eq!(store.list_posts(2, 100).unwrap().len(), 2);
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
