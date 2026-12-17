//! Account-scoped topic, radar and preset records.
use super::{Account, Result};
use exd_core::SettingsPreset;

/// Local and synced names occupy separate namespaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresetSource {
    /// Local only.
    Local,
    /// Imported from sync.
    Synced,
}
/// Unique keyword match within a chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RadarHit {
    /// Matched message.
    pub message_id: i64,
    /// Keyword that matched.
    pub keyword: String,
    /// Unix time.
    pub at: i64,
}
impl Account {
    /// Hide a forum thread, idempotently.
    pub async fn hide_topic(&self, chat: i64, topic: i64) -> Result<()> {
        let a = self.id;
        self.store
            .run(move |db| {
                db.execute(
                    "INSERT INTO hidden_topics VALUES (?,?,?) ON CONFLICT DO NOTHING",
                    (a, chat, topic),
                )?;
                Ok(())
            })
            .await
    }
    /// Restore a forum thread.
    pub async fn show_topic(&self, chat: i64, topic: i64) -> Result<()> {
        let a = self.id;
        self.store
            .run(move |db| {
                db.execute(
                    "DELETE FROM hidden_topics WHERE account_id=? AND chat_id=? AND topic_id=?",
                    (a, chat, topic),
                )?;
                Ok(())
            })
            .await
    }
    /// List hidden roots for a forum.
    pub async fn hidden_topics(&self, chat: i64) -> Result<Vec<i64>> {
        let a = self.id;
        const QUERY: &str = "SELECT topic_id
             FROM hidden_topics
             WHERE account_id=? AND chat_id=?
             ORDER BY topic_id";
        self.store
            .run(move |db| {
                let mut q = db.prepare(QUERY)?;
                Ok(q.query_map((a, chat), |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?)
            })
            .await
    }
    /// Record a match once per keyword.
    pub async fn record_hit(&self, chat: i64, hit: RadarHit) -> Result<()> {
        let a = self.id;
        self.store
            .run(move |db| {
                db.execute(
                    "INSERT INTO radar_hits VALUES (?,?,?,?,?) ON CONFLICT DO NOTHING",
                    (a, chat, hit.message_id, hit.keyword, hit.at),
                )?;
                Ok(())
            })
            .await
    }
    /// List recent matches.
    pub async fn hits(&self, chat: i64, limit: u16) -> Result<Vec<RadarHit>> {
        let a = self.id;
        const QUERY: &str = "SELECT message_id,keyword,hit_at
             FROM radar_hits
             WHERE account_id=? AND chat_id=?
             ORDER BY hit_at DESC LIMIT ?";
        self.store
            .run(move |db| {
                let mut q = db.prepare(QUERY)?;
                Ok(q.query_map((a, chat, limit), |r| {
                    Ok(RadarHit {
                        message_id: r.get(0)?,
                        keyword: r.get(1)?,
                        at: r.get(2)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?)
            })
            .await
    }
    /// Store a validated, credential-free preset by name.
    pub async fn save_preset(&self, source: PresetSource, preset: SettingsPreset) -> Result<()> {
        let a = self.id;
        const QUERY: &str = "INSERT INTO settings_presets
             VALUES (?,?,?,?)
             ON CONFLICT(account_id,synced,name)
             DO UPDATE SET payload=excluded.payload";
        self.store
            .run(move |db| {
                db.execute(
                    QUERY,
                    (
                        a,
                        &preset.name,
                        source == PresetSource::Synced,
                        preset.export()?,
                    ),
                )?;
                Ok(())
            })
            .await
    }
    /// List a preset namespace by display name.
    pub async fn presets(&self, source: PresetSource) -> Result<Vec<SettingsPreset>> {
        let a = self.id;
        const QUERY: &str = "SELECT payload
             FROM settings_presets
             WHERE account_id=? AND synced=?
             ORDER BY name COLLATE NOCASE";
        self.store
            .run(move |db| {
                let mut q = db.prepare(QUERY)?;
                q.query_map((a, source == PresetSource::Synced), |r| {
                    r.get::<_, String>(0)
                })?
                .map(|s| Ok(SettingsPreset::import(&s?)?))
                .collect()
            })
            .await
    }
    /// Delete a named preset from one namespace.
    pub async fn delete_preset(&self, source: PresetSource, name: String) -> Result<()> {
        let a = self.id;
        self.store
            .run(move |db| {
                db.execute(
                    "DELETE FROM settings_presets WHERE account_id=? AND synced=? AND name=?",
                    (a, source == PresetSource::Synced, name),
                )?;
                Ok(())
            })
            .await
    }
}
