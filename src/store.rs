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
