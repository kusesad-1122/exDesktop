//! Merge server history with local retention and edit markers.
use std::collections::BTreeMap;

use exd_proto::Message;
use exd_store::Message as Archived;

/// Row to display on a conversation timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryEntry {
    /// A current message. Local history can provide earlier versions.
    Live {
        /// Live TDLib message.
        message: Box<Message>,
        /// At least one previous version is available.
        edit_history: bool,
    },
    /// Last retained snapshot of a permanently deleted message.
    Deleted(Archived),
}

impl HistoryEntry {
    /// Conversation containing the row.
    pub fn chat_id(&self) -> i64 {
        match self {
            Self::Live { message, .. } => message.chat_id,
            Self::Deleted(message) => message.chat,
        }
    }

    /// Message ID in the conversation.
    pub fn message_id(&self) -> i64 {
        match self {
            Self::Live { message, .. } => message.id,
            Self::Deleted(message) => message.id,
        }
    }

    /// Unix date of the original message.
    pub fn sent_at(&self) -> i64 {
        match self {
            Self::Live { message, .. } => message.date,
            Self::Deleted(message) => message.snapshot.at,
        }
    }

    /// At least one previous version is available.
    pub fn has_edits(&self) -> bool {
        match self {
            Self::Live { edit_history, .. } => *edit_history,
            Self::Deleted(message) => message.has_edits,
        }
    }
}

/// Merge one chat's history page with retained records for the same interval.
/// A permanent deletion takes precedence over a stale cached live row.
pub fn merge_history_with_deleted(
    chat_id: i64,
    messages: Vec<Message>,
    retained: Vec<Archived>,
) -> Vec<HistoryEntry> {
    let mut rows = BTreeMap::new();
    for message in messages.into_iter().filter(|m| m.chat_id == chat_id) {
        rows.insert(
            message.id,
            HistoryEntry::Live {
                edit_history: false,
                message: Box::new(message),
            },
        );
    }
    for archived in retained.into_iter().filter(|m| m.chat == chat_id) {
        if archived.deleted.is_some() {
            rows.insert(archived.id, HistoryEntry::Deleted(archived));
        } else if let Some(HistoryEntry::Live { edit_history, .. }) = rows.get_mut(&archived.id) {
            *edit_history = archived.has_edits;
        }
    }
    let mut result: Vec<_> = rows.into_values().collect();
    result.sort_by_key(|row| (row.sent_at(), row.message_id()));
    result
}
