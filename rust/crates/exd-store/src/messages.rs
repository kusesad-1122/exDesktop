//! Archived content is frozen after deletion.
use super::{Account, Result};
use rusqlite::{OptionalExtension, Row, TransactionBehavior};

/// Content at a specific time, including the original media summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// Unix timestamp.
    pub at: i64,
    /// Text or caption.
    pub body: String,
    /// Optional media summary.
    pub media: Option<String>,
}
/// Cause supplied by the update handler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Deletion {
    /// Individual removal.
    Single,
    /// Moderator action affecting a batch.
    AdminBatch,
}
/// A scoped archive row, optionally marked as deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// Chat identifier.
    pub chat: i64,
    /// Identifier within the chat.
    pub id: i64,
    /// Current or last known content.
    pub snapshot: Snapshot,
    /// Deletion time and cause.
    pub deleted: Option<(i64, Deletion)>,
}
const SELECT: &str =
    "SELECT a.chat_id,a.message_id,a.sent_at,a.body,a.media,d.deleted_at,d.admin_batch
    FROM message_archive a LEFT JOIN deleted_messages d USING(account_id,chat_id,message_id)";
fn row(r: &Row<'_>) -> rusqlite::Result<Message> {
    let deleted = match r.get::<_, Option<i64>>(5)? {
        Some(at) => Some((
            at,
            if r.get(6)? {
                Deletion::AdminBatch
            } else {
                Deletion::Single
            },
        )),
        None => None,
    };
    Ok(Message {
        chat: r.get(0)?,
        id: r.get(1)?,
        snapshot: Snapshot {
            at: r.get(2)?,
            body: r.get(3)?,
            media: r.get(4)?,
        },
        deleted,
    })
}
impl Account {
    /// Archive a snapshot. Replaying stale history never overwrites edited or deleted rows.
    pub async fn archive(&self, chat: i64, id: i64, value: Snapshot) -> Result<bool> {
        let account = self.id;
        self.store
            .run(move |db| {
                Ok(db.execute(
                    "INSERT INTO message_archive(account_id,chat_id,message_id,sent_at,body,media)
             VALUES(?,?,?,?,?,?) ON CONFLICT(account_id,chat_id,message_id) DO NOTHING",
                    (account, chat, id, value.at, value.body, value.media),
                )? > 0)
            })
            .await
    }
    /// Save the previous content at the edit timestamp and replace it atomically.
    pub async fn edit(&self, chat: i64, id: i64, value: Snapshot) -> Result<bool> {
        let account = self.id;
        const QUERY: &str =
            "INSERT INTO message_edits(account_id,chat_id,message_id,edited_at,body,media)
             SELECT account_id,chat_id,message_id,?4,body,media
             FROM message_archive
             WHERE account_id=?1 AND chat_id=?2 AND message_id=?3 AND (body<>?5 OR media IS NOT ?6)
             AND NOT EXISTS(SELECT 1
             FROM deleted_messages
             WHERE account_id=?1 AND chat_id=?2 AND message_id=?3)";
        const QUERY_2: &str = "UPDATE message_archive
             SET body=?4,media=?5
             WHERE account_id=?1 AND chat_id=?2 AND message_id=?3";
        self.store
            .run(move |db| {
                let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                let changed = tx.execute(
                    QUERY,
                    (account, chat, id, value.at, &value.body, &value.media),
                )?;
                if changed > 0 {
                    tx.execute(QUERY_2, (account, chat, id, value.body, value.media))?;
                }
                tx.commit()?;
                Ok(changed > 0)
            })
            .await
    }
    /// Return original versions in chronological order with stable ties.
    pub async fn edits(&self, chat: i64, id: i64) -> Result<Vec<Snapshot>> {
        let account = self.id;
        const QUERY: &str = "SELECT edited_at,body,media
             FROM message_edits
             WHERE account_id=? AND chat_id=? AND message_id=?
             ORDER BY edited_at,id";
        self.store
            .run(move |db| {
                let mut q = db.prepare(QUERY)?;
                Ok(q.query_map((account, chat, id), |r| {
                    Ok(Snapshot {
                        at: r.get(0)?,
                        body: r.get(1)?,
                        media: r.get(2)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?)
            })
            .await
    }
    /// Mark known rows atomically. Duplicate remote updates are idempotent.
    pub async fn mark_deleted(
        &self,
        chat: i64,
        ids: Vec<i64>,
        cause: Deletion,
        at: i64,
    ) -> Result<usize> {
        let account = self.id;
        const QUERY: &str = "INSERT INTO deleted_messages
             SELECT account_id,chat_id,message_id,?4,?5
             FROM message_archive
             WHERE account_id=?1 AND chat_id=?2 AND message_id=?3
             ON CONFLICT DO NOTHING";
        self.store
            .run(move |db| {
                let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                let mut count = 0;
                {
                    let mut q = tx.prepare(QUERY)?;
                    for id in ids {
                        count +=
                            q.execute((account, chat, id, at, cause == Deletion::AdminBatch))?;
                    }
                }
                tx.commit()?;
                Ok(count)
            })
            .await
    }
    /// Explicit second deletion. Passing None removes all retained deletions in this chat only.
    pub async fn purge_deleted(&self, chat: i64, id: Option<i64>) -> Result<usize> {
        let account = self.id;
        const QUERY: &str = "DELETE
             FROM radar_hits
             WHERE account_id=?1 AND chat_id=?2 AND (?3 IS NULL OR message_id=?3)
             AND message_id IN (SELECT message_id
             FROM deleted_messages
             WHERE account_id=?1 AND chat_id=?2)";
        const QUERY_2: &str = "DELETE
             FROM message_archive
             WHERE account_id=?1 AND chat_id=?2 AND (?3 IS NULL OR message_id=?3)
             AND message_id IN (SELECT message_id
             FROM deleted_messages
             WHERE account_id=?1 AND chat_id=?2)";
        self.store
            .run(move |db| {
                let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                tx.execute(QUERY, (account, chat, id))?;
                let n = tx.execute(QUERY_2, (account, chat, id))?;
                tx.commit()?;
                Ok(n)
            })
            .await
    }
    /// Fetch one message with its retention marker.
    pub async fn message(&self, chat: i64, id: i64) -> Result<Option<Message>> {
        let account = self.id;
        self.store
            .run(move |db| {
                Ok(db
                    .query_row(
                        &format!(
                            "{SELECT} WHERE a.account_id=? AND a.chat_id=? AND a.message_id=?"
                        ),
                        (account, chat, id),
                        row,
                    )
                    .optional()?)
            })
            .await
    }
    /// Search active and retained messages by literal FTS phrase, newest first.
    pub async fn search(&self, query: String, limit: u16) -> Result<Vec<Message>> {
        let account = self.id;
        self.store
            .run(move |db| {
                let phrase = format!("\"{}\"", query.replace('"', "\"\""));
                let query = format!(
                    "{SELECT} JOIN archive_fts ON archive_fts.rowid=a.id
                WHERE a.account_id=? AND archive_fts MATCH ?
                ORDER BY a.sent_at DESC,a.id DESC LIMIT ?"
                );
                let mut q = db.prepare(&query)?;
                Ok(q.query_map((account, phrase, limit), row)?
                    .collect::<rusqlite::Result<_>>()?)
            })
            .await
    }
}
