//! Materialized positions for the chat list.
use std::{cmp::Reverse, collections::HashMap};

use crate::{Chat, ChatFolder, ChatList, Event};

/// Maintains list positions and folder metadata from ordered TDLib updates.
#[derive(Default)]
pub struct ChatIndex {
    chats: HashMap<i64, Chat>,
    folders: Vec<ChatFolder>,
    main_position: i32,
}

impl ChatIndex {
    /// Insert a chat fetched by getChat or received via updateNewChat.
    pub fn insert(&mut self, chat: Chat) {
        self.chats.insert(chat.id, chat);
    }

    /// Apply a chat ordering or folder update.
    pub fn apply(&mut self, event: &Event) {
        match event {
            Event::NewChat { chat } => self.insert(chat.clone()),
            Event::ChatPosition { chat_id, position } => {
                if let Some(chat) = self.chats.get_mut(chat_id) {
                    chat.positions.retain(|old| old.list != position.list);
                    if position.order != 0 {
                        chat.positions.push(position.clone());
                    }
                }
            }
            Event::ChatLastMessage {
                chat_id,
                last_message,
                positions,
            } => {
                if let Some(chat) = self.chats.get_mut(chat_id) {
                    chat.last_message.clone_from(last_message);
                    chat.positions.clone_from(positions);
                }
            }
            Event::ChatReadInbox {
                chat_id,
                last_read_inbox_message_id,
                unread_count,
            } => {
                if let Some(chat) = self.chats.get_mut(chat_id) {
                    chat.unread_count = *unread_count;
                    chat.last_read_inbox_message_id = *last_read_inbox_message_id;
                }
            }
            Event::ChatUnreadMentions {
                chat_id,
                unread_mention_count,
            } => {
                if let Some(chat) = self.chats.get_mut(chat_id) {
                    chat.unread_mentions = *unread_mention_count;
                }
            }
            Event::ChatFolders {
                chat_folders,
                main_chat_list_position,
            } => {
                self.folders.clone_from(chat_folders);
                self.main_position = *main_chat_list_position;
            }
            _ => {}
        }
    }

    /// Look up a chat without sorting the index.
    pub fn chat(&self, id: i64) -> Option<&Chat> {
        self.chats.get(&id)
    }

    /// Chat list in TDLib sort order. The ID descending breaks ties in order.
    pub fn ordered(&self, list: ChatList) -> Vec<&Chat> {
        let mut ordered = self
            .chats
            .values()
            .filter_map(|chat| {
                let position = chat
                    .positions
                    .iter()
                    .find(|p| p.list == list && p.order != 0)?;
                Some((position.order, chat))
            })
            .collect::<Vec<_>>();
        ordered.sort_unstable_by_key(|(order, chat)| (Reverse(*order), Reverse(chat.id)));
        ordered.into_iter().map(|(_, chat)| chat).collect()
    }

    /// Folder metadata and the main list's position among the folders.
    pub fn folders(&self) -> (&[ChatFolder], i32) {
        (&self.folders, self.main_position)
    }

    /// Count loaded main-list chats with unread messages and sum their mentions.
    pub fn unread_summary(&self) -> (usize, u64) {
        self.chats
            .values()
            .filter(|chat| {
                chat.positions
                    .iter()
                    .any(|p| p.list == ChatList::Main && p.order != 0)
            })
            .fold((0, 0), |(unread, mentions), chat| {
                (
                    unread + usize::from(chat.unread_count > 0),
                    mentions + chat.unread_mentions.max(0) as u64,
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sorting_update_and_removal_are_stable() -> Result<(), Box<dyn std::error::Error>> {
        let mut index = ChatIndex::default();
        for (id, order) in [(1, "500"), (2, "500"), (3, "501")] {
            let event = serde_json::from_value(json!({
                "@type":"updateNewChat","chat":{
                    "id":id,"type":{"@type":"chatTypePrivate"},"title":"chat",
                    "positions":[{"list":{"@type":"chatListMain"},"is_pinned":false,"order":order}]
                }
            }))?;
            index.apply(&event);
        }
        let ids = |index: &ChatIndex| {
            index
                .ordered(ChatList::Main)
                .into_iter()
                .map(|chat| chat.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&index), vec![3, 2, 1]);
        let event = serde_json::from_value(json!({
            "@type":"updateChatPosition","chat_id":3,
            "position":{"list":{"@type":"chatListMain"},"order":"0","is_pinned":false}
        }))?;
        index.apply(&event);
        assert_eq!(ids(&index), vec![2, 1]);
        Ok(())
    }
}
