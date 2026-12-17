//! Privacy middleware for typed TDLib commands and updates.
mod flood;
mod history;
mod radar;
mod safety;
mod streamer;
mod ttl;

pub use flood::{Fold, folds};
pub use history::{HistoryEntry, merge_history_with_deleted};
pub use radar::{MatchMode, Radar, RadarError, RadarRule, Scope};
pub use safety::{
    LinkFlag, LinkWarning, PasteWarning, SecretKind, inspect_entities, inspect_link, inspect_paste,
};
pub use streamer::{
    ChatMask, IdMode, PeerException, PeerKind, PhoneMode, StreamerPolicy, UsernameMode,
};
pub use ttl::SavedMedia;

use std::{collections::HashMap, path::PathBuf, time::Duration};

use exd_core::Privacy;
use exd_proto::{
    ChatSource, ChatType, ClientError, Command, Content, Event, Message, MessageReplyTo, ReadMode,
    Reply, TdSession, TelegramBackend,
};
use exd_store::{Account, Deletion, MessageMetadata, RadarHit, Snapshot};
use thiserror::Error;

use ttl::Captures;

/// Privacy pipeline error.
#[derive(Debug, Error)]
pub enum PrivacyError {
    /// The backing archive or radar database failed.
    #[error(transparent)]
    Store(#[from] exd_store::Error),
    /// A generated follow-up request or typed call failed.
    #[error(transparent)]
    Protocol(#[from] ClientError),
    /// A local media transfer failed.
    #[error(transparent)]
    Media(#[from] std::io::Error),
}

/// Radar match ready for display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RadarEvent {
    /// Chat in which the text matched.
    pub chat_id: i64,
    /// Persisted match.
    pub hit: RadarHit,
}

/// An inbound event after filtering, with side effects and presentation hints.
pub struct Inbound {
    /// Original event after removing sponsored material when configured.
    pub event: Option<Event>,
    /// Typed commands to submit, such as sending offline after a receipt.
    pub commands: Vec<Command>,
    /// Newly persisted radar hits.
    pub radar: Vec<RadarEvent>,
    /// Warnings for the message's link entities.
    pub links: Vec<LinkWarning>,
    /// Captured media that has been saved in the account directory.
    pub saved_media: Vec<SavedMedia>,
    /// Number of new permanent deletion markers added.
    pub retained_deletions: usize,
    /// Number of automatic commands sent by the integrated driver.
    pub sent_commands: usize,
}

/// Per-account outbound and inbound privacy policy.
pub struct PrivacyLayer {
    config: Privacy,
    account: Account,
    radar: Radar,
    chats: HashMap<i64, ChatType>,
    captures: Captures,
}

impl PrivacyLayer {
    /// Build a layer using the current account's archive and native cache root.
    pub fn new(config: Privacy, account: Account, tdlib_dir: PathBuf) -> Self {
        Self {
            config: config.effective(),
            account,
            radar: Radar::default(),
            chats: HashMap::new(),
            captures: Captures::new(tdlib_dir),
        }
    }

    /// Update runtime switches. Pending TTL actions are discarded when disabled.
    pub fn configure(&mut self, config: Privacy) {
        let config = config.effective();
        if !config.save_ttl {
            self.captures.clear();
        }
        self.config = config;
    }

    /// Replace the compiled keyword rules.
    pub fn set_radar(&mut self, radar: Radar) {
        self.radar = radar;
    }

    /// Set the explicit, account-scoped output directory for saved media.
    pub fn set_media_folder(&mut self, folder: Option<PathBuf>) {
        self.captures.set_destination(folder);
    }

    /// Check pasted data when the paste guard is enabled.
    pub fn paste_warning(&self, text: &str) -> Option<PasteWarning> {
        self.config
            .paste_guard
            .then(|| inspect_paste(text))
            .flatten()
    }

    /// Apply ghost and ad-block rules to an outgoing command.
    /// None means no request should be sent.
    pub fn outbound(&self, command: Command) -> Option<Command> {
        match command {
            Command::ViewMessages {
                mode: ReadMode::Normal,
                ..
            } if self.config.ghost_read => None,
            Command::SendChatAction { .. } if self.config.ghost_typing => None,
            Command::OpenStory { .. } if self.config.ghost_stories => None,
            Command::SetOnline(true) if self.config.ghost_online => Some(Command::SetOnline(false)),
            Command::GetSponsoredMessages(_) if self.config.block_ads => None,
            command => Some(command),
        }
    }

    /// Remember a chat type and filter proxy-promoted positions. A chat listed
    /// exclusively as a proxy promotion is suppressed.
    pub fn filter_chat(&mut self, chat: &mut exd_proto::Chat) -> bool {
        self.chats.insert(chat.id, chat.kind);
        !self.config.block_ads || !strip_positions(&mut chat.positions)
    }

    /// Run an allowed request and ingest its history or file response.
    pub async fn call<B: TelegramBackend>(
        &mut self,
        session: &TdSession<B>,
        command: Command,
        now: i64,
        timeout: Duration,
    ) -> Result<Option<Reply>, PrivacyError> {
        let is_history = matches!(command, Command::GetChatHistory(_));
        let Some(command) = self.outbound(command) else {
            return Ok(None);
        };
        let mut reply = session.call(command, timeout).await?;
        match &mut reply {
            Reply::Messages(messages) if is_history => self.ingest_history(messages).await?,
            Reply::Chat(chat) => {
                if !self.filter_chat(chat) {
                    return Ok(None);
                }
            }
            Reply::SponsoredMessages(messages) if self.config.block_ads => messages.clear(),
            Reply::File(file) if self.config.save_ttl => {
                self.captures.on_file(file, now).await?;
            }
            _ => {}
        }
        Ok(Some(reply))
    }

    /// Drive one event and execute its automatic actions through the typed session.
    pub async fn handle_event<B: TelegramBackend>(
        &mut self,
        session: &TdSession<B>,
        event: Event,
        now: i64,
        timeout: Duration,
    ) -> Result<Inbound, PrivacyError> {
        // Offline is a reaction to the server receipt, independent of archive I/O.
        let acknowledged =
            self.config.ghost_offline && matches!(event, Event::MessageSendSucceeded { .. });
        if acknowledged {
            session.call(Command::SetOnline(false), timeout).await?;
        }
        let mut result = self.inbound(event, now).await?;
        result.sent_commands = usize::from(acknowledged);
        for command in std::mem::take(&mut result.commands) {
            if acknowledged && matches!(command, Command::SetOnline(false)) {
                continue;
            }
            if let Some(command) = self.outbound(command) {
                let reply = session.call(command, timeout).await?;
                result.sent_commands += 1;
                if self.config.save_ttl
                    && let Reply::File(file) = reply
                {
                    result
                        .saved_media
                        .extend(self.captures.on_file(&file, now).await?);
                }
            }
        }
        Ok(result)
    }

    /// Apply inbound policy and return typed side effects for a caller with its own driver.
    pub async fn inbound(&mut self, mut event: Event, now: i64) -> Result<Inbound, PrivacyError> {
        let mut result = Inbound {
            event: None,
            commands: Vec::new(),
            radar: Vec::new(),
            links: Vec::new(),
            saved_media: Vec::new(),
            retained_deletions: 0,
            sent_commands: 0,
        };
        match &mut event {
            Event::NewChat { chat } => {
                self.chats.insert(chat.id, chat.kind);
                if self.config.block_ads && strip_positions(&mut chat.positions) {
                    return Ok(result);
                }
            }
            Event::ChatPosition { position, .. }
                if self.config.block_ads && position.source == Some(ChatSource::MtprotoProxy) =>
            {
                let mut removal = position.clone();
                // Clear a formerly visible promotion from the consumer's index.
                removal.order = 0;
                removal.source = None;
                *position = removal;
            }
            Event::ChatLastMessage { positions, .. } if self.config.block_ads => {
                strip_positions(positions);
            }
            Event::NewMessage { message } => {
                self.archive(message).await?;
                if let Some(text) = message.content.formatted_text() {
                    result.links = inspect_entities(text);
                    if self.config.keyword_radar && !message.is_outgoing {
                        for keyword in self
                            .radar
                            .matches(&text.text, self.chats.get(&message.chat_id).copied())
                        {
                            let hit = RadarHit {
                                message_id: message.id,
                                keyword: keyword.into(),
                                at: now,
                            };
                            if self
                                .account
                                .record_hit(message.chat_id, hit.clone())
                                .await?
                            {
                                result.radar.push(RadarEvent {
                                    chat_id: message.chat_id,
                                    hit,
                                });
                            }
                        }
                    }
                }
                if self.config.save_ttl {
                    let (download, saved) = self.captures.on_message(message, now).await?;
                    result.commands.extend(download.map(Command::DownloadFile));
                    result.saved_media = saved;
                }
            }
            Event::MessageSendSucceeded { message, .. } => {
                if self.config.ghost_offline {
                    result.commands.push(Command::SetOnline(false));
                }
                self.archive(message).await?;
            }
            Event::MessageContent {
                chat_id,
                message_id,
                new_content,
            } if self.archive_enabled() => {
                self.account
                    .observe_content(
                        *chat_id,
                        *message_id,
                        snapshot(new_content, now),
                        self.config.edit_history,
                    )
                    .await?;
            }
            Event::MessageEdited {
                chat_id,
                message_id,
                edit_date,
            } if self.archive_enabled() => {
                self.account
                    .observe_edit_date(*chat_id, *message_id, *edit_date, self.config.edit_history)
                    .await?;
            }
            Event::DeleteMessages {
                chat_id,
                message_ids,
                is_permanent: true,
                from_cache: false,
            } if self.config.keep_deleted => {
                let mut ids = message_ids.clone();
                ids.sort_unstable();
                ids.dedup();
                let cause = if ids.len() > 1 {
                    Deletion::AdminBatch
                } else {
                    Deletion::Single
                };
                result.retained_deletions =
                    self.account.mark_deleted(*chat_id, ids, cause, now).await?;
            }
            Event::File { file } if self.config.save_ttl => {
                result.saved_media = self.captures.on_file(file, now).await?;
            }
            _ => {}
        }
        result.event = Some(event);
        Ok(result)
    }

    /// Archive history returned by TDLib without replacing newer revisions.
    pub async fn ingest_history(&self, messages: &[Message]) -> Result<(), PrivacyError> {
        for message in messages {
            self.archive(message).await?;
        }
        Ok(())
    }

    /// Merge a fetched page with retention markers in the requested ID range.
    pub async fn merge_page(
        &self,
        chat: i64,
        messages: Vec<Message>,
        oldest: Option<i64>,
        newest: Option<i64>,
        limit: u32,
    ) -> Result<Vec<HistoryEntry>, PrivacyError> {
        let mut retained = self.account.retained(chat, oldest, newest, limit).await?;
        retained.retain(|m| m.deleted.is_none() || self.config.keep_deleted);
        Ok(merge_history_with_deleted(chat, messages, retained))
    }

    /// Permanently remove one retained message or all deletions in a chat.
    pub async fn purge_deleted(
        &self,
        chat: i64,
        message: Option<i64>,
    ) -> Result<usize, PrivacyError> {
        Ok(self.account.purge_deleted(chat, message).await?)
    }

    /// Compute fold metadata for a chronological group history.
    pub fn fold_history(&self, chat: i64, messages: &[Message]) -> Vec<Fold> {
        if self.config.collapse_flood
            && matches!(
                self.chats.get(&chat),
                Some(ChatType::BasicGroup | ChatType::Supergroup { is_channel: false })
            )
        {
            folds(messages)
        } else {
            Vec::new()
        }
    }

    fn archive_enabled(&self) -> bool {
        self.config.keep_deleted || self.config.edit_history
    }

    async fn archive(&self, message: &Message) -> Result<(), PrivacyError> {
        if self.archive_enabled() && message.sending_state.is_none() {
            let metadata = MessageMetadata {
                sender_id: message.sender_id.and_then(|sender| sender.id()),
                topic_id: message.topic_id.and_then(|topic| topic.id()),
                reply_to_id: match message.reply_to {
                    Some(MessageReplyTo::Message { message_id, .. }) => Some(message_id),
                    _ => None,
                },
                edit_date: message.edit_date,
            };
            self.account
                .archive_with_metadata(
                    message.chat_id,
                    message.id,
                    snapshot(&message.content, message.date),
                    metadata,
                )
                .await?;
        }
        Ok(())
    }
}

fn strip_positions(positions: &mut Vec<exd_proto::ChatPosition>) -> bool {
    let initial = positions.len();
    positions.retain(|position| position.source != Some(ChatSource::MtprotoProxy));
    initial > 0 && positions.is_empty()
}

fn snapshot(content: &Content, at: i64) -> Snapshot {
    let body = content
        .formatted_text()
        .map_or_else(String::new, |text| text.text.clone());
    let media = content.media_kind().map(|kind| {
        content
            .file()
            .map_or_else(|| kind.to_owned(), |file| format!("{kind}:{}", file.id))
    });
    Snapshot { at, body, media }
}
