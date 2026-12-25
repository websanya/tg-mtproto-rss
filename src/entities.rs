//! Convert Telegram `MessageEntity` spans (UTF-16 code-unit offsets) to clean HTML
//! suitable for RSS `<description>` payloads.

use grammers_tl_types::enums::MessageEntity;

/// Escape HTML special characters (`&`, `<`, `>`, `"`, `'`).
fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

fn is_safe_http_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

struct Span {
    start: usize, // UTF-16 code unit index
    end: usize,   // UTF-16 code unit index (exclusive)
    open: String,
    close: &'static str,
}

fn entity_to_span(entity: &MessageEntity, utf16: &[u16]) -> Option<Span> {
    let (offset, length, open, close): (i32, i32, String, &'static str) = match entity {
        MessageEntity::Bold(e) => (e.offset, e.length, "<b>".into(), "</b>"),
        MessageEntity::Italic(e) => (e.offset, e.length, "<i>".into(), "</i>"),
        MessageEntity::Underline(e) => (e.offset, e.length, "<u>".into(), "</u>"),
        MessageEntity::Strike(e) => (e.offset, e.length, "<s>".into(), "</s>"),
        MessageEntity::Spoiler(e) => (
            e.offset,
            e.length,
            "<span class=\"tg-spoiler\">".into(),
            "</span>",
        ),
        MessageEntity::Code(e) => (e.offset, e.length, "<code>".into(), "</code>"),
        MessageEntity::Pre(e) => {
            let lang = e.language.trim();
            let open = if !lang.is_empty()
                && lang
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'+')
            {
                format!("<pre><code class=\"language-{lang}\">")
            } else {
                "<pre><code>".to_string()
            };
            (e.offset, e.length, open, "</code></pre>")
        }
        MessageEntity::Blockquote(e) => {
            (e.offset, e.length, "<blockquote>".into(), "</blockquote>")
        }
        MessageEntity::TextUrl(e) => {
            if !is_safe_http_url(&e.url) {
                return None;
            }
            (
                e.offset,
                e.length,
                format!("<a href=\"{}\">", html_escape(e.url.trim())),
                "</a>",
            )
        }
        MessageEntity::Url(e) => {
            let start = usize::try_from(e.offset).ok()?;
            let len = usize::try_from(e.length).ok()?;
            let end = start.checked_add(len)?;
            if end > utf16.len() {
                return None;
            }
            let raw = String::from_utf16_lossy(&utf16[start..end]);
            let href = if is_safe_http_url(&raw) {
                raw.trim().to_string()
            } else {
                format!("https://{}", raw.trim())
            };
            (
                e.offset,
                e.length,
                format!("<a href=\"{}\">", html_escape(&href)),
                "</a>",
            )
        }
        _ => return None,
    };

    let start = usize::try_from(offset).ok()?;
    let len = usize::try_from(length).ok()?;
    let end = start.checked_add(len)?;
    if len == 0 || start >= utf16.len() {
        return None;
    }
    let end = end.min(utf16.len());
    Some(Span {
        start,
        end,
        open,
        close,
    })
}

/// Render Telegram message `text` + `entities` (measured in UTF-16 code units)
/// into safe HTML. Falls back to escaped plain text when `entities` is empty.
pub fn entities_to_html(text: &str, entities: &[MessageEntity]) -> String {
    if entities.is_empty() {
        return html_escape(text).replace('\n', "<br/>\n");
    }

    let utf16: Vec<u16> = text.encode_utf16().collect();
    let mut spans: Vec<Span> = entities
        .iter()
        .filter_map(|e| entity_to_span(e, &utf16))
        .collect();

    if spans.is_empty() {
        return html_escape(text).replace('\n', "<br/>\n");
    }

    // Outer spans first (start ASC, end DESC) so nested tags close in LIFO order.
    spans.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| b.end.cmp(&a.end)));

    // Collect boundary positions.
    let mut points = Vec::with_capacity(spans.len() * 2 + 2);
    points.push(0usize);
    points.push(utf16.len());
    for s in &spans {
        points.push(s.start);
        points.push(s.end);
    }
    points.sort_unstable();
    points.dedup();

    // Maintain an active stack of open span indices to keep HTML well-nested
    // even if two Telegram entities partially overlap.
    let mut active: Vec<usize> = Vec::new();
    let mut out = String::with_capacity(text.len() + spans.len() * 16);

    for window in points.windows(2) {
        let pos = window[0];
        let next = window[1];

        // Close any active spans ending at `pos` (re-opening inner overlapping ones).
        let mut to_reopen: Vec<usize> = Vec::new();
        while let Some(&top) = active.last() {
            if spans[top].end == pos {
                out.push_str(spans[top].close);
                active.pop();
            } else if active.iter().any(|&idx| spans[idx].end == pos) {
                out.push_str(spans[top].close);
                active.pop();
                to_reopen.push(top);
            } else {
                break;
            }
        }
        for idx in to_reopen.into_iter().rev() {
            out.push_str(&spans[idx].open);
            active.push(idx);
        }

        // Open all spans starting at `pos`.
        for (idx, span) in spans.iter().enumerate() {
            if span.start == pos {
                out.push_str(&span.open);
                active.push(idx);
            }
        }

        if pos < next {
            let chunk = String::from_utf16_lossy(&utf16[pos..next]);
            let in_pre = active
                .iter()
                .any(|&idx| spans[idx].open.starts_with("<pre>"));
            let escaped = html_escape(&chunk);
            if in_pre {
                out.push_str(&escaped);
            } else {
                out.push_str(&escaped.replace('\n', "<br/>\n"));
            }
        }
    }

    while let Some(top) = active.pop() {
        out.push_str(spans[top].close);
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use grammers_tl_types::types;

    #[test]
    fn utf16_offsets_handle_emoji_surrogate_pairs() {
        // "🚀 Hi!" -> "🚀" is 2 UTF-16 code units, " " is 1, "Hi" is 2 (offset=3, len=2).
        let text = "🚀 Hi!";
        let entities = vec![MessageEntity::Bold(types::MessageEntityBold {
            offset: 3,
            length: 2,
        })];
        assert_eq!(entities_to_html(text, &entities), "🚀 <b>Hi</b>!");
    }

    #[test]
    fn text_url_escapes_and_blocks_javascript_scheme() {
        let text = "safe bad";
        let entities = vec![
            MessageEntity::TextUrl(types::MessageEntityTextUrl {
                offset: 0,
                length: 4,
                url: "https://example.com/?a=1&b=2".into(),
            }),
            MessageEntity::TextUrl(types::MessageEntityTextUrl {
                offset: 5,
                length: 3,
                url: "javascript:alert(1)".into(),
            }),
        ];
        assert_eq!(
            entities_to_html(text, &entities),
            "<a href=\"https://example.com/?a=1&amp;b=2\">safe</a> bad"
        );
    }

    #[test]
    fn nested_bold_and_italic_with_cyrillic() {
        // "Привет мир" -> 0..10 bold, 7..10 italic
        let text = "Привет мир";
        let entities = vec![
            MessageEntity::Bold(types::MessageEntityBold {
                offset: 0,
                length: 10,
            }),
            MessageEntity::Italic(types::MessageEntityItalic {
                offset: 7,
                length: 3,
            }),
        ];
        assert_eq!(
            entities_to_html(text, &entities),
            "<b>Привет <i>мир</i></b>"
        );
    }

    #[test]
    fn clamps_span_extending_into_stripped_promo_and_drops_crlf_shift() {
        let raw = "Первая\r\nВажно\r\nПодписаться";
        let stripped = crate::store::strip_trailing_promo(raw, "Канал");
        assert_eq!(stripped, "Первая\r\nВажно");
        // UTF-16: "Первая"(6) + "\r\n"(2) + "Важно"(5) = 13; promo starts at 15.
        let entities = vec![
            MessageEntity::Bold(types::MessageEntityBold {
                offset: 8,
                length: 18,
            }),
            MessageEntity::Italic(types::MessageEntityItalic {
                offset: 15,
                length: 11,
            }),
            MessageEntity::Url(types::MessageEntityUrl {
                offset: 8,
                length: 18,
            }),
        ];
        assert_eq!(
            entities_to_html(&stripped, &entities),
            "Первая\r<br/>\n<b>Важно</b>"
        );
    }
}
