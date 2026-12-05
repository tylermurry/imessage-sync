//! Rendering of one immutable Markdown batch.
//!
//! Structural safety: YAML strings are double-quoted with every non-printable
//! character escaped; headings and list items are forced onto one line; message
//! bodies are placed in fenced code blocks whose fence is longer than any
//! backtick run inside the text, so message content can never forge headings,
//! front matter, or terminate its own block. Text inside the fence is verbatim.

use crate::model::{Body, Conversation, Message};
use crate::timeutil::format_iso_utc;
use std::fmt::Write;

pub const MARKDOWN_SCHEMA_VERSION: u32 = 1;

fn yaml_printable(c: char) -> bool {
    matches!(c as u32,
        0x20..=0x7E | 0x85 | 0xA0..=0xD7FF | 0xE000..=0xFEFE | 0xFF00..=0xFFFD | 0x10000..=0x10FFFF)
}

/// Quote a string as a YAML double-quoted scalar.
pub fn yaml_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if yaml_printable(c) => out.push(c),
            c if (c as u32) <= 0xFFFF => {
                let _ = write!(out, "\\u{:04X}", c as u32);
            }
            c => {
                let _ = write!(out, "\\U{:08X}", c as u32);
            }
        }
    }
    out.push('"');
    out
}

/// Collapse a value onto a single line for headings/list items.
pub fn single_line(s: &str) -> String {
    let replaced: String = s
        .chars()
        .map(|c| {
            if c.is_control() || c == '\u{2028}' || c == '\u{2029}' {
                ' '
            } else {
                c
            }
        })
        .collect();
    let trimmed = replaced.trim();
    if trimmed.is_empty() {
        "(blank)".to_string()
    } else {
        trimmed.to_string()
    }
}

fn longest_run(s: &str, ch: char) -> usize {
    let (mut best, mut cur) = (0, 0);
    for c in s.chars() {
        if c == ch {
            cur += 1;
            best = best.max(cur);
        } else {
            cur = 0;
        }
    }
    best
}

/// Wrap text verbatim in a fenced code block that it cannot terminate.
pub fn fenced(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let fence = "`".repeat(longest_run(&normalized, '`').max(2) + 1);
    let mut out = String::new();
    out.push_str(&fence);
    out.push_str("text\n");
    out.push_str(&normalized);
    if !normalized.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&fence);
    out.push('\n');
    out
}

/// Inline code span that cannot be broken by backticks in the value.
fn code_span(s: &str) -> String {
    let s = single_line(s);
    let ticks = "`".repeat(longest_run(&s, '`') + 1);
    if s.starts_with('`') || s.ends_with('`') {
        format!("{ticks} {s} {ticks}")
    } else {
        format!("{ticks}{s}{ticks}")
    }
}

fn sender_label(m: &Message) -> String {
    match m.direction {
        crate::model::Direction::Outgoing => "Me".to_string(),
        crate::model::Direction::Incoming => m
            .sender
            .as_deref()
            .map(single_line)
            .unwrap_or_else(|| "Unknown sender".to_string()),
    }
}

fn metadata_comment(m: &Message) -> String {
    let mut meta = serde_json::Map::new();
    meta.insert("guid".into(), m.guid.clone().into());
    meta.insert("rowid".into(), m.rowid.into());
    meta.insert("direction".into(), m.direction.as_str().into());
    meta.insert("kind".into(), m.kind.as_str().into());
    if let Some(s) = &m.service {
        meta.insert("service".into(), s.clone().into());
    }
    if let Some(ts) = m.timestamp_ms {
        meta.insert("timestamp_ms".into(), ts.into());
    }
    let json = serde_json::Value::Object(meta).to_string();
    // '>' only occurs inside JSON strings, where > is equivalent; this
    // guarantees the HTML comment cannot be closed early.
    format!("<!-- imessage-sync: {} -->", json.replace('>', "\\u003e"))
}

pub fn render(
    conv: &Conversation,
    messages: &[Message],
    batch_id: &str,
    exported_at_ms: i64,
) -> String {
    let mut s = String::new();
    let conv_type = match conv.is_group {
        Some(true) => "group",
        Some(false) => "direct",
        None => "unknown",
    };
    let title = conv.title();
    let _ = writeln!(s, "---");
    let _ = writeln!(s, "schema_version: {MARKDOWN_SCHEMA_VERSION}");
    let _ = writeln!(s, "batch_id: {}", yaml_quote(batch_id));
    let _ = writeln!(s, "conversation_id: {}", yaml_quote(&conv.id));
    let _ = writeln!(s, "conversation_name: {}", yaml_quote(&title));
    let _ = writeln!(s, "conversation_type: {conv_type}");
    let _ = writeln!(
        s,
        "exported_at_utc: {}",
        yaml_quote(&format_iso_utc(exported_at_ms))
    );
    let _ = writeln!(s, "message_count: {}", messages.len());
    let times: Vec<i64> = messages.iter().filter_map(|m| m.timestamp_ms).collect();
    if let (Some(first), Some(last)) = (times.iter().min(), times.iter().max()) {
        let _ = writeln!(
            s,
            "first_message_utc: {}",
            yaml_quote(&format_iso_utc(*first))
        );
        let _ = writeln!(
            s,
            "last_message_utc: {}",
            yaml_quote(&format_iso_utc(*last))
        );
    }
    let _ = writeln!(s, "---\n");
    let _ = writeln!(s, "# Conversation: {}\n", single_line(&title));

    if !conv.participants.is_empty() {
        let _ = writeln!(s, "## Participants");
        for p in &conv.participants {
            let _ = writeln!(s, "- {}", single_line(p));
        }
        s.push('\n');
    }

    let _ = writeln!(s, "## Messages\n");
    for m in messages {
        let when = m
            .timestamp_ms
            .map(format_iso_utc)
            .unwrap_or_else(|| "unknown-time".to_string());
        let _ = writeln!(s, "### {when} — {}", sender_label(m));
        let _ = writeln!(s, "{}\n", metadata_comment(m));
        match &m.body {
            Body::Text(t) => s.push_str(&fenced(t)),
            Body::NoText => {
                let what = if !m.attachments.is_empty() || m.has_attachments_flag {
                    "_[No text: attachment only]_"
                } else {
                    "_[No text available for this message]_"
                };
                let _ = writeln!(s, "{what}");
            }
            Body::Undecodable => {
                let _ = writeln!(
                    s,
                    "_[Text unavailable: rich-text body could not be decoded by imessage-sync v1]_"
                );
            }
        }
        if !m.attachments.is_empty() || (m.has_attachments_flag && m.body != Body::NoText) {
            s.push('\n');
            if m.attachments.is_empty() {
                let _ = writeln!(s, "- Attachment: (details unavailable; not exported)");
            }
            for a in &m.attachments {
                let name = a
                    .name
                    .as_deref()
                    .map(code_span)
                    .unwrap_or_else(|| "(unnamed)".to_string());
                match &a.mime_type {
                    Some(mime) => {
                        let _ = writeln!(
                            s,
                            "- Attachment: {name} ({}; not exported)",
                            single_line(mime)
                        );
                    }
                    None => {
                        let _ = writeln!(s, "- Attachment: {name} (not exported)");
                    }
                }
            }
        }
        s.push('\n');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaml_quoting() {
        assert_eq!(yaml_quote("a\"b\\c\nd"), "\"a\\\"b\\\\c\\nd\"");
        assert_eq!(yaml_quote("\u{0007}\u{FEFF}"), "\"\\u0007\\uFEFF\"");
        assert_eq!(yaml_quote("日本 👋"), "\"日本 👋\"");
    }

    #[test]
    fn fence_outgrows_backticks() {
        let t = "```\n# not a heading\n````";
        let f = fenced(t);
        assert!(f.starts_with("`````text\n"));
        assert!(f.ends_with("\n`````\n"));
    }

    #[test]
    fn single_line_strips_breaks() {
        assert_eq!(single_line("a\nb\r\tc"), "a b  c");
        assert_eq!(single_line("\n"), "(blank)");
    }
}
