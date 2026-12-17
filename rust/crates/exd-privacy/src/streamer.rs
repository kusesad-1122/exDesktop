//! Presentation privacy rules shared by future UI surfaces.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Kind of conversation used for per-type masking rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerKind {
    /// One-to-one conversation.
    Private,
    /// Chat with a bot.
    Bot,
    /// Group.
    Group,
    /// Broadcast channel.
    Channel,
}

/// Select which presentation data should be obscured.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatMask {
    /// Hide the avatar.
    pub avatar: bool,
    /// Hide the title or sender name.
    pub name: bool,
    /// Hide the chat preview or message text.
    pub text: bool,
}
const FULL: ChatMask = ChatMask {
    avatar: true,
    name: true,
    text: true,
};

/// Explicit per-peer exception.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PeerException {
    /// Reveal this chat.
    Shown,
    /// Hide all masked fields in this chat.
    Hidden,
}

/// Display treatment of a phone number.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PhoneMode {
    /// Render the real number.
    #[default]
    Shown,
    /// Preserve the first digit and mask the rest.
    Spoiler,
    /// Render the caller's localized unknown-number label.
    Unknown,
}

/// Display treatment of a username.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UsernameMode {
    /// Render the real username.
    #[default]
    Shown,
    /// Use the UI's spoiler treatment.
    Spoiler,
    /// Hide the field.
    Hidden,
}

/// Display treatment of an ID.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum IdMode {
    /// Render the real ID.
    #[default]
    Shown,
    /// Expose only two characters at each end.
    Middle,
    /// Mask the entire ID.
    Full,
}

/// Streamer mode settings. This model has no rendering or native hooks.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StreamerPolicy {
    /// Streamer mode is active.
    pub active: bool,
    /// Force every category to hide sensitive content by default.
    pub full: bool,
    /// Apply masking outside the chat list too.
    pub everywhere: bool,
    /// Mask self profile fields.
    pub hide_profile: bool,
    /// Mask the self name.
    pub hide_name: bool,
    /// Mask the self avatar.
    pub hide_avatar: bool,
    /// Suppress notifications while active.
    pub mute_notifications: bool,
    /// Treatment of the phone number.
    pub phone: PhoneMode,
    /// Treatment of usernames.
    pub username: UsernameMode,
    /// Treatment of native IDs.
    pub id: IdMode,
    /// Direct chat rules.
    pub private: ChatMask,
    /// Bot chat rules.
    pub bots: ChatMask,
    /// Group chat rules.
    pub groups: ChatMask,
    /// Channel chat rules.
    pub channels: ChatMask,
    /// Per-chat exceptions keyed by native chat ID.
    pub exceptions: BTreeMap<i64, PeerException>,
}

impl StreamerPolicy {
    /// Resolve masking for a chat, including a forced per-peer exception.
    pub fn chat_mask(&self, chat: i64, kind: PeerKind, chat_list: bool) -> ChatMask {
        if !self.active || !(chat_list || self.everywhere || self.full) {
            return ChatMask::default();
        }
        match self.exceptions.get(&chat) {
            Some(PeerException::Shown) => ChatMask::default(),
            Some(PeerException::Hidden) => FULL,
            None if self.full => FULL,
            None => match kind {
                PeerKind::Private => self.private,
                PeerKind::Bot => self.bots,
                PeerKind::Group => self.groups,
                PeerKind::Channel => self.channels,
            },
        }
    }

    /// Determine which self profile fields should be hidden.
    pub fn self_mask(&self) -> ChatMask {
        ChatMask {
            avatar: self.active && (self.full || self.hide_avatar),
            name: self.active && (self.full || self.hide_name),
            text: self.active && (self.full || self.hide_profile),
        }
    }

    /// Resolve phone masking including the normal hide-phone preference.
    pub fn phone_mode(&self, hide_phone: bool) -> PhoneMode {
        match (self.active, self.full, self.phone, hide_phone) {
            (true, true, _, _) => PhoneMode::Unknown,
            (true, false, mode, _) if mode != PhoneMode::Shown => mode,
            (_, _, _, true) => PhoneMode::Spoiler,
            _ => PhoneMode::Shown,
        }
    }

    /// Resolve the username treatment.
    pub fn username_mode(&self) -> UsernameMode {
        match (self.active, self.full) {
            (false, _) => UsernameMode::Shown,
            (true, true) => UsernameMode::Hidden,
            _ => self.username,
        }
    }

    /// Render a masked account ID as plain text.
    pub fn mask_id(&self, id: &str) -> String {
        let mode = if !self.active {
            IdMode::Shown
        } else if self.full {
            IdMode::Full
        } else {
            self.id
        };
        let n = id.chars().count();
        id.chars()
            .enumerate()
            .map(|(i, c)| match mode {
                IdMode::Shown => c,
                IdMode::Middle if n > 4 && (i < 2 || i >= n - 2) => c,
                _ => '•',
            })
            .collect()
    }

    /// Render a phone for the caller's surface or return None for the unknown label.
    pub fn mask_phone(&self, phone: &str, hide_phone: bool) -> Option<String> {
        let mut first = true;
        match self.phone_mode(hide_phone) {
            PhoneMode::Unknown => None,
            PhoneMode::Shown => Some(phone.to_owned()),
            PhoneMode::Spoiler => Some(
                phone
                    .chars()
                    .map(|c| {
                        if c.is_numeric() && !std::mem::replace(&mut first, false) {
                            '•'
                        } else {
                            c
                        }
                    })
                    .collect(),
            ),
        }
    }

    /// Whether the notification layer should mute a new notification.
    pub fn notifications_muted(&self) -> bool {
        self.active && self.mute_notifications
    }
}
