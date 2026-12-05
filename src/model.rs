//! Conversion of raw database rows into exportable conversations/messages.

use crate::attributed::decode_attributed_body;
use crate::db::{ChatRow, RawRange};
use crate::fsutil::sha256_hex;
use crate::timeutil::apple_to_unix_ms;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Incoming,
    Outgoing,
}

impl Direction {
    pub fn as_str(self) -> &'static str {
        match self {
            Direction::Incoming => "incoming",
            Direction::Outgoing => "outgoing",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Message,
    /// Tapback/reaction rows (`associated_message_type` 2000–3999).
    Reaction,
    /// Group events such as renames or membership changes (`item_type != 0`).
    SystemEvent,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Message => "message",
            Kind::Reaction => "reaction",
            Kind::SystemEvent => "system_event",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    Text(String),
    /// No plain text stored (e.g. attachment-only or system rows).
    NoText,
    /// A rich `attributedBody` exists but could not be decoded safely.
    Undecodable,
}

#[derive(Debug, Clone)]
pub struct Attachment {
    pub name: Option<String>,
    pub mime_type: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Message {
    pub rowid: i64,
    pub guid: String,
    pub timestamp_ms: Option<i64>,
    pub direction: Direction,
    /// Raw handle (phone number or email) of an incoming message's sender.
    pub sender: Option<String>,
    /// Contact name for `sender`, when contacts lookup is enabled and matches.
    pub sender_name: Option<String>,
    pub service: Option<String>,
    pub kind: Kind,
    pub body: Body,
    pub attachments: Vec<Attachment>,
    pub has_attachments_flag: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Participant {
    /// Raw handle (phone number or email).
    pub handle: String,
    /// Contact name, when contacts lookup is enabled and matches.
    pub name: Option<String>,
}

impl Participant {
    pub fn new(handle: impl Into<String>) -> Participant {
        Participant {
            handle: handle.into(),
            name: None,
        }
    }

    /// Name if known, otherwise the handle.
    pub fn label(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.handle)
    }
}

#[derive(Debug, Clone)]
pub struct Conversation {
    /// `chat.guid`, or a documented fallback (`chat-rowid:<n>`,
    /// `unassigned:<sender>`).
    pub id: String,
    pub display_name: Option<String>,
    pub chat_identifier: Option<String>,
    pub is_group: Option<bool>,
    pub participants: Vec<Participant>,
}

impl Conversation {
    /// Filename/state-safe key: a hash prefix, never a raw identifier.
    pub fn key(&self) -> String {
        conversation_key(&self.id)
    }

    pub fn title(&self) -> String {
        if let Some(n) = &self.display_name {
            return n.clone();
        }
        if self.is_group != Some(true) && self.participants.len() == 1 {
            return self.participants[0].label().to_string();
        }
        if !self.participants.is_empty() {
            return self
                .participants
                .iter()
                .map(Participant::label)
                .collect::<Vec<_>>()
                .join(", ");
        }
        self.chat_identifier
            .clone()
            .unwrap_or_else(|| "Unnamed conversation".to_string())
    }
}

pub fn conversation_key(id: &str) -> String {
    format!("chat-{}", &sha256_hex(id.as_bytes())[..16])
}

#[derive(Debug, Default, Clone, Copy)]
pub struct BuildStats {
    pub undecodable_bodies: usize,
    pub unassigned_messages: usize,
    pub multi_chat_messages: usize,
}

#[derive(Debug, Clone)]
pub struct ConversationBatch {
    pub conversation: Conversation,
    pub messages: Vec<Message>,
}

fn resolve_body(text: Option<String>, attributed: Option<&[u8]>, stats: &mut BuildStats) -> Body {
    // U+FFFC is Apple's inline attachment placeholder, not user text.
    let clean = |s: String| s.replace('\u{FFFC}', "");
    if let Some(t) = text.map(clean).filter(|t| !t.trim().is_empty()) {
        return Body::Text(t);
    }
    match attributed {
        Some(blob) => match decode_attributed_body(blob).map(clean) {
            Some(t) if !t.trim().is_empty() => Body::Text(t),
            Some(_) => Body::NoText,
            None => {
                stats.undecodable_bodies += 1;
                Body::Undecodable
            }
        },
        None => Body::NoText,
    }
}

fn chat_conversation(chat: &ChatRow, handles: Vec<String>) -> Conversation {
    let participants: Vec<Participant> = handles.into_iter().map(Participant::new).collect();
    let is_group = match chat.style {
        Some(43) => Some(true),
        Some(45) => Some(false),
        _ if participants.len() > 1 => Some(true),
        _ if participants.len() == 1 => Some(false),
        _ => None,
    };
    Conversation {
        id: chat
            .guid
            .clone()
            .unwrap_or_else(|| format!("chat-rowid:{}", chat.rowid)),
        display_name: chat.display_name.clone(),
        chat_identifier: chat.chat_identifier.clone(),
        is_group,
        participants,
    }
}

/// Group raw rows into one batch per conversation, each sorted by message
/// timestamp then ROWID. A message that belongs to several chats is placed in
/// each of them; a message with no chat membership goes to an
/// `unassigned:<sender>` conversation rather than being dropped.
pub fn build_batches(raw: RawRange, stats: &mut BuildStats) -> Vec<ConversationBatch> {
    let RawRange {
        messages,
        memberships,
        chats,
        mut participants,
        mut attachments,
    } = raw;
    let mut groups: BTreeMap<String, ConversationBatch> = BTreeMap::new();

    for row in messages {
        let kind = if (2000..4000).contains(&row.associated_message_type) {
            Kind::Reaction
        } else if row.item_type != 0 {
            Kind::SystemEvent
        } else {
            Kind::Message
        };
        let message = Message {
            rowid: row.rowid,
            guid: row.guid,
            timestamp_ms: apple_to_unix_ms(row.date_raw),
            direction: if row.is_from_me {
                Direction::Outgoing
            } else {
                Direction::Incoming
            },
            sender: row.sender_handle.clone(),
            sender_name: None,
            service: row.service,
            kind,
            body: resolve_body(row.text, row.attributed_body.as_deref(), stats),
            attachments: attachments
                .remove(&row.rowid)
                .unwrap_or_default()
                .into_iter()
                .map(|a| Attachment {
                    name: a.transfer_name.and_then(|n| safe_basename(&n)),
                    mime_type: a.mime_type.filter(|m| !m.is_empty()),
                })
                .collect(),
            has_attachments_flag: row.has_attachments_flag,
        };

        let chat_ids = memberships.get(&row.rowid).cloned().unwrap_or_default();
        let mut conversations: Vec<Conversation> = chat_ids
            .iter()
            .map(|id| match chats.get(id) {
                Some(chat) => {
                    let p = participants.get(id).cloned().unwrap_or_default();
                    chat_conversation(chat, p)
                }
                None => Conversation {
                    id: format!("chat-rowid:{id}"),
                    display_name: None,
                    chat_identifier: None,
                    is_group: None,
                    participants: Vec::new(),
                },
            })
            .collect();
        if conversations.is_empty() {
            stats.unassigned_messages += 1;
            let who = row.sender_handle.unwrap_or_else(|| "unknown".to_string());
            conversations.push(Conversation {
                id: format!("unassigned:{who}"),
                display_name: Some("Messages without a conversation".to_string()),
                chat_identifier: None,
                is_group: None,
                participants: Vec::new(),
            });
        } else if conversations.len() > 1 {
            stats.multi_chat_messages += 1;
        }
        for conv in conversations {
            groups
                .entry(conv.id.clone())
                .or_insert_with(|| ConversationBatch {
                    conversation: conv,
                    messages: Vec::new(),
                })
                .messages
                .push(message.clone());
        }
    }
    participants.clear();

    let mut out: Vec<ConversationBatch> = groups.into_values().collect();
    for b in &mut out {
        b.messages
            .sort_by_key(|m| (m.timestamp_ms.unwrap_or(i64::MIN), m.rowid));
    }
    out
}

/// Keep only the final path component of an attachment name; never expose
/// directories. Returns `None` for empty/odd names.
fn safe_basename(name: &str) -> Option<String> {
    let base = name.rsplit('/').next().unwrap_or("").trim();
    if base.is_empty() || base == "." || base == ".." {
        None
    } else {
        Some(base.to_string())
    }
}

/// Fill in contact names for senders and participants. Raw handles are kept.
pub fn apply_contacts(batches: &mut [ConversationBatch], book: &crate::contacts::ContactBook) {
    for b in batches {
        for p in &mut b.conversation.participants {
            p.name = book.name_for(&p.handle).map(str::to_string);
        }
        for m in &mut b.messages {
            m.sender_name = m
                .sender
                .as_deref()
                .and_then(|h| book.name_for(h))
                .map(str::to_string);
        }
    }
}
