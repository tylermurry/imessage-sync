//! Rendering of one immutable Markdown batch: a plain, readable transcript
//! (title, participants, then one timestamped heading per message). No
//! machine metadata is written.
//!
//! Structural safety: headings and list items are forced onto one line, and
//! message bodies are placed in fenced code blocks whose fence is longer than
//! any backtick run inside the text, so message content can never forge
//! headings or terminate its own block. Text inside the fence is verbatim.

use crate::model::{Body, Conversation, Message};
use crate::timeutil::format_iso_utc;
use std::fmt::Write;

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
            .sender_name
            .as_deref()
            .or(m.sender.as_deref())
            .map(single_line)
            .unwrap_or_else(|| "Unknown sender".to_string()),
    }
}

pub fn render(conv: &Conversation, messages: &[Message]) -> String {
    let mut s = String::new();
    let title = conv.title();
    let _ = writeln!(s, "# Conversation: {}\n", single_line(&title));

    if !conv.participants.is_empty() {
        let _ = writeln!(s, "## Participants");
        for p in &conv.participants {
            match &p.name {
                Some(name) => {
                    let _ = writeln!(s, "- {} ({})", single_line(name), single_line(&p.handle));
                }
                None => {
                    let _ = writeln!(s, "- {}", single_line(&p.handle));
                }
            }
        }
        s.push('\n');
    }

    let _ = writeln!(s, "## Messages\n");
    for m in messages {
        let when = m
            .timestamp_ms
            .map(format_iso_utc)
            .unwrap_or_else(|| "unknown-time".to_string());
        let _ = writeln!(s, "### {when} — {}\n", sender_label(m));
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
