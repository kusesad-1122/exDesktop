//! Deterministic folding of contiguous bursts from the same sender.
use exd_proto::{Content, Message, Sender};

const MIN_RUN: usize = 4;
const MAX_GAP: i64 = 300;
const MAX_TEXT: usize = 20;

/// Mark the first message and the range covered by a fold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fold {
    /// Group containing the burst.
    pub chat_id: i64,
    /// Visible first message.
    pub first_id: i64,
    /// Last hidden message.
    pub last_id: i64,
    /// Count of messages represented by the fold.
    pub hidden_count: usize,
}

enum Candidate {
    Noise,
    Text(Vec<char>),
}
fn classify(message: &Message) -> Option<Candidate> {
    if message.forward_info.is_some() || message.reply_to.is_some() || message.has_reply_markup {
        return None;
    }
    match &message.content {
        Content::Sticker { .. }
        | Content::Animation { .. }
        | Content::VideoNote { .. }
        | Content::Dice => Some(Candidate::Noise),
        Content::Text { text } => {
            let text = text.text.trim();
            if text.is_empty() || text.chars().count() > MAX_TEXT {
                None
            } else if text.chars().all(|c| !c.is_alphanumeric()) {
                Some(Candidate::Noise)
            } else {
                Some(Candidate::Text(
                    text.chars()
                        .flat_map(char::to_lowercase)
                        .filter(|c| c.is_alphanumeric())
                        .collect(),
                ))
            }
        }
        _ => None,
    }
}

fn similar(a: &[char], b: &[char]) -> bool {
    if a == b {
        return true;
    }
    if a.len().min(b.len()) < 6 || a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    let mismatch = short
        .iter()
        .zip(long)
        .position(|(l, r)| l != r)
        .unwrap_or(short.len());
    if short.len() == long.len() {
        short[mismatch + 1..] == long[mismatch + 1..]
    } else {
        short[mismatch..] == long[mismatch + 1..]
    }
}

fn continues(
    first: &Message,
    last: &Message,
    next: &Message,
    head: &Candidate,
    incoming: &Candidate,
) -> bool {
    first.chat_id == next.chat_id
        && matches!(
            first.sender_id,
            Some(Sender::User { .. } | Sender::Chat { .. })
        )
        && first.sender_id == next.sender_id
        && next
            .date
            .checked_sub(last.date)
            .is_some_and(|gap| (0..=MAX_GAP).contains(&gap))
        && next
            .date
            .checked_sub(first.date)
            .is_some_and(|gap| gap <= MAX_GAP)
        && match (head, incoming) {
            (Candidate::Noise, Candidate::Noise) => true,
            (Candidate::Text(a), Candidate::Text(b)) => similar(a, b),
            _ => false,
        }
}

/// Find collapsible runs in a chronological conversation slice.
pub fn folds(messages: &[Message]) -> Vec<Fold> {
    let mut result = Vec::new();
    let mut start = 0;
    while start < messages.len() {
        let first = &messages[start];
        let Some(head) = classify(first) else {
            start += 1;
            continue;
        };
        let mut end = start + 1;
        while end < messages.len() {
            let next = &messages[end];
            if !classify(next).is_some_and(|candidate| {
                continues(first, &messages[end - 1], next, &head, &candidate)
            }) {
                break;
            }
            end += 1;
        }
        if end - start >= MIN_RUN {
            result.push(Fold {
                chat_id: first.chat_id,
                first_id: first.id,
                last_id: messages[end - 1].id,
                hidden_count: end - start - 1,
            });
        }
        start = end;
    }
    result
}
