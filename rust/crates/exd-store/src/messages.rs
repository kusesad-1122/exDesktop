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
/// Optional identity fields present after the v2 migration.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MessageMetadata {
    /// Native user or chat sender identifier.
    pub sender_id: Option<i64>,
    /// Native topic or thread identifier.
    pub topic_id: Option<i64>,
    /// The ID of the original message being replied to.
    pub reply_to_id: Option<i64>,
    /// Most recent acknowledged edit date.
    pub edit_date: i64,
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
    /// Sender, topic and reply information.
    pub metadata: MessageMetadata,
    /// Earlier versions exist for the archived message.
    pub has_edits: bool,
}
const EDITS_EXIST: &str = "EXISTS(SELECT 1 FROM message_edits e
    WHERE e.account_id=a.account_id AND e.chat_id=a.chat_id AND e.message_id=a.message_id)";
const SELECT: &str = concat!(
    "SELECT a.chat_id,a.message_id,a.sent_at,a.body,a.media,d.deleted_at,d.admin_batch,",
    "a.sender_id,a.topic_id,a.reply_to_id,a.edit_date,",
    "EXISTS(SELECT 1 FROM message_edits e WHERE e.account_id=a.account_id AND e.chat_id=a.chat_id AND e.message_id=a.message_id) ",
    "FROM message_archive a LEFT JOIN deleted_messages d USING(account_id,chat_id,message_id)"
);
const ACTIVE: &str = "SELECT body,media,edit_date,pending_content_edit FROM message_archive a
    WHERE account_id=?1 AND chat_id=?2 AND message_id=?3
      AND NOT EXISTS(SELECT 1 FROM deleted_messages d
       WHERE d.account_id=a.account_id AND d.chat_id=a.chat_id AND d.message_id=a.message_id)";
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
        metadata: MessageMetadata {
            sender_id: r.get(7)?,
            topic_id: r.get(8)?,
            reply_to_id: r.get(9)?,
            edit_date: r.get(10)?,
        },
        has_edits: r.get(11)?,
    })
}
impl Account {
    /// Archive a snapshot. Replaying stale history never overwrites edited or deleted rows.
    pub async fn archive(&self, chat: i64, id: i64, value: Snapshot) -> Result<bool> {
        self.archive_with_metadata(chat, id, value, MessageMetadata::default())
            .await
    }

    /// Insert an initial snapshot and its native identity fields.
    pub async fn archive_with_metadata(
        &self,
        chat: i64,
        id: i64,
        value: Snapshot,
        metadata: MessageMetadata,
    ) -> Result<bool> {
        let account = self.id;
        self.store.run(move |db| {
            Ok(db.execute(
                "INSERT INTO message_archive(account_id,chat_id,message_id,sent_at,body,media,sender_id,topic_id,reply_to_id,edit_date)
                 VALUES(?,?,?,?,?,?,?,?,?,?) ON CONFLICT(account_id,chat_id,message_id) DO NOTHING",
                (account, chat, id, value.at, value.body, value.media,
                 metadata.sender_id, metadata.topic_id, metadata.reply_to_id, metadata.edit_date),
            )? > 0)
        }).await
    }

    /// Save the previous version at the edit timestamp and replace it atomically.
    pub async fn edit(&self, chat: i64, id: i64, value: Snapshot) -> Result<bool> {
        self.change_content(chat, id, value, true, false).await
    }

    /// Apply a content update and optionally record the previous body and media.
    /// The subsequent metadata update can attach the exact server edit date.
    pub async fn observe_content(
        &self,
        chat: i64,
        id: i64,
        value: Snapshot,
        retain: bool,
    ) -> Result<bool> {
        self.change_content(chat, id, value, retain, true).await
    }

    async fn change_content(
        &self,
        chat: i64,
        id: i64,
        value: Snapshot,
        retain: bool,
        pending: bool,
    ) -> Result<bool> {
        let account = self.id;
        self.store.run(move |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let previous: Option<(String, Option<String>)> =
                tx.query_row(ACTIVE, (account, chat, id), |row| Ok((row.get(0)?, row.get(1)?))).optional()?;
            let Some((body, media)) = previous else { return Ok(false) };
            if body == value.body && media == value.media {
                return Ok(false);
            }

            let mut edit_id = None;
            if retain {
                tx.execute(
                    "INSERT INTO message_edits(account_id,chat_id,message_id,edited_at,body,media) VALUES(?,?,?,?,?,?)",
                    (account, chat, id, value.at, body, media),
                )?;
                edit_id = pending.then(|| tx.last_insert_rowid());
            }
            tx.execute(
                "UPDATE message_archive SET body=?4,media=?5,pending_content_edit=?6,
                 edit_date=CASE WHEN ?7 THEN edit_date ELSE max(edit_date,?8) END
                 WHERE account_id=?1 AND chat_id=?2 AND message_id=?3",
                (account, chat, id, value.body, value.media, edit_id, pending, value.at),
            )?;
            tx.commit()?;
            Ok(true)
        }).await
    }

    /// Associate a content revision with its server timestamp, or retain the
    /// prior snapshot when the server only reports a metadata edit.
    pub async fn observe_edit_date(
        &self,
        chat: i64,
        id: i64,
        at: i64,
        retain: bool,
    ) -> Result<bool> {
        let account = self.id;
        self.store.run(move |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let previous = tx.query_row(ACTIVE, (account, chat, id), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?,
                    row.get::<_, i64>(2)?, row.get::<_, Option<i64>>(3)?))
            }).optional()?;
            let Some((body, media, previous_date, pending_edit)) = previous else { return Ok(false) };
            if at < previous_date || at <= 0 || (at == previous_date && pending_edit.is_none()) {
                return Ok(false);
            }
            if let Some(edit_id) = pending_edit {
                tx.execute("UPDATE message_edits SET edited_at=? WHERE id=?", (at, edit_id))?;
            } else if retain {
                tx.execute(
                    "INSERT INTO message_edits(account_id,chat_id,message_id,edited_at,body,media) VALUES(?,?,?,?,?,?)",
                    (account, chat, id, at, body, media),
                )?;
            }
            tx.execute(
                "UPDATE message_archive SET edit_date=?4,pending_content_edit=NULL
                 WHERE account_id=?1 AND chat_id=?2 AND message_id=?3",
                (account, chat, id, at),
            )?;
            tx.commit()?;
            Ok(true)
        }).await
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
        self.purge_retained(Some(chat), id).await
    }

    /// Remove retained deletions across all conversations of this account.
    pub async fn purge_all_deleted(&self) -> Result<usize> {
        self.purge_retained(None, None).await
    }

    async fn purge_retained(&self, chat: Option<i64>, id: Option<i64>) -> Result<usize> {
        let account = self.id;
        const QUERY: &str = "DELETE
             FROM radar_hits
             WHERE account_id=?1 AND (?2 IS NULL OR chat_id=?2) AND (?3 IS NULL OR message_id=?3)
             AND (chat_id, message_id) IN (SELECT chat_id, message_id
             FROM deleted_messages
             WHERE account_id=?1 AND (?2 IS NULL OR chat_id=?2))";
        const QUERY_2: &str = "DELETE
             FROM message_archive
             WHERE account_id=?1 AND (?2 IS NULL OR chat_id=?2) AND (?3 IS NULL OR message_id=?3)
             AND (chat_id, message_id) IN (SELECT chat_id, message_id
             FROM deleted_messages
             WHERE account_id=?1 AND (?2 IS NULL OR chat_id=?2))";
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
    /// Saved deletions and edit markers in one chat's requested ID range.
    /// The result is ordered from newest to oldest.
    pub async fn retained(
        &self,
        chat: i64,
        oldest: Option<i64>,
        newest: Option<i64>,
        limit: u32,
    ) -> Result<Vec<Message>> {
        let account = self.id;
        self.store
            .run(move |db| {
                let query = format!(
                    "{SELECT} WHERE a.account_id=?1 AND a.chat_id=?2
                 AND (?3 IS NULL OR a.message_id>=?3) AND (?4 IS NULL OR a.message_id<=?4)
                 AND (d.deleted_at IS NOT NULL OR {EDITS_EXIST})
                 ORDER BY a.message_id DESC LIMIT ?5"
                );
                let mut q = db.prepare(&query)?;
                Ok(q.query_map((account, chat, oldest, newest, limit), row)?
                    .collect::<rusqlite::Result<_>>()?)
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
