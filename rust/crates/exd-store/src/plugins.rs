//! Persistent plugin state, per-plugin permission grants and sanitized activity audit log.
use std::collections::BTreeSet;

use super::{Result, Store};
use rusqlite::{Connection, OptionalExtension};

/// Stored plugin installation state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginRecord {
    /// Stable plugin identifier.
    pub plugin_id: String,
    /// Origin label (`builtin` or `local`).
    pub source: String,
    /// Whether the plugin is currently enabled.
    pub enabled: bool,
    /// Whether the plugin is pinned to the top of the catalog.
    pub pinned: bool,
    /// Cumulative runtime error count.
    pub error_count: i64,
    /// Most recent sanitized error summary, if any.
    pub last_error: Option<String>,
    /// JSON object storing user-editable plugin settings.
    pub config_json: String,
    /// Stored source code for locally imported plugins.
    pub source_code: Option<String>,
    /// SHA-256 hex digest of the plugin source.
    pub sha256: String,
    /// Unix timestamp of initial installation.
    pub installed_at: i64,
    /// Unix timestamp of the latest state update.
    pub updated_at: i64,
}

/// Stored permission decision for a plugin capability and optional scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginPermissionRecord {
    /// Target plugin identifier.
    pub plugin_id: String,
    /// Capability key (for example `Network`, `Files`, `SendMessage`).
    pub permission: String,
    /// Optional scope (for example an HTTPS domain or authorized directory).
    pub scope: String,
    /// Persisted decision (`deny`, `allow_once`, or `allow_always`).
    pub decision: String,
    /// Unix timestamp when the decision was recorded.
    pub updated_at: i64,
}

/// Sanitized plugin activity log entry. Never contains blocked sensitive plaintext.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginAuditEntry {
    /// Monotonic database row identifier.
    pub id: i64,
    /// Unix timestamp in seconds.
    pub timestamp: i64,
    /// Plugin identifier associated with the event.
    pub plugin_id: String,
    /// Host action or lifecycle event name.
    pub action: String,
    /// Enforcement decision (for example `allowed`, `denied`, `blocked_secret`).
    pub decision: String,
    /// Sanitized summary of the target; never includes sensitive plaintext.
    pub target_summary: String,
}

const INSERT_PLUGIN: &str = "INSERT INTO plugins(
                plugin_id, source, enabled, pinned, error_count, last_error,
                config_json, source_code, sha256, installed_at, updated_at
            ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)";

fn write_plugin(db: &Connection, query: &str, record: &PluginRecord) -> Result<()> {
    db.execute(
        query,
        (
            &record.plugin_id,
            &record.source,
            i64::from(record.enabled),
            i64::from(record.pinned),
            record.error_count,
            &record.last_error,
            &record.config_json,
            &record.source_code,
            &record.sha256,
            record.installed_at,
            record.updated_at,
        ),
    )?;
    Ok(())
}

fn write_permission(db: &Connection, record: &PluginPermissionRecord) -> Result<()> {
    db.execute(
        "INSERT INTO plugin_permissions(plugin_id, permission, scope, decision, updated_at)
         VALUES (?1,?2,?3,?4,?5) ON CONFLICT(plugin_id, permission, scope) DO UPDATE SET
         decision=excluded.decision, updated_at=excluded.updated_at",
        (
            &record.plugin_id,
            &record.permission,
            &record.scope,
            &record.decision,
            record.updated_at,
        ),
    )?;
    Ok(())
}

fn write_audit(
    db: &Connection,
    timestamp: i64,
    plugin: &str,
    action: &str,
    decision: &str,
    summary: &str,
) -> Result<i64> {
    db.execute(
        "INSERT INTO plugin_audit_log(timestamp, plugin_id, action, decision, target_summary)
         VALUES (?1,?2,?3,?4,?5)",
        (timestamp, plugin, action, decision, summary),
    )?;
    Ok(db.last_insert_rowid())
}

impl Store {
    /// Insert or update a plugin state record.
    pub async fn upsert_plugin(&self, record: PluginRecord) -> Result<()> {
        let query = format!(
            "{INSERT_PLUGIN} ON CONFLICT(plugin_id) DO UPDATE SET
                source=excluded.source,
                enabled=excluded.enabled,
                pinned=excluded.pinned,
                error_count=excluded.error_count,
                last_error=excluded.last_error,
                config_json=excluded.config_json,
                source_code=excluded.source_code,
                sha256=excluded.sha256,
                updated_at=excluded.updated_at"
        );
        self.run(move |db| write_plugin(db, &query, &record)).await
    }

    /// Insert a reviewed plugin, its initial permission decisions and its audit event atomically.
    pub async fn install_plugin(
        &self,
        record: PluginRecord,
        permissions: Vec<PluginPermissionRecord>,
    ) -> Result<()> {
        self.run(move |db| {
            let tx = db.transaction()?;
            write_plugin(&tx, INSERT_PLUGIN, &record)?;
            for permission in &permissions {
                write_permission(&tx, permission)?;
            }
            write_audit(
                &tx,
                record.updated_at,
                &record.plugin_id,
                "install",
                "allowed",
                "reviewed_source",
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Fetch a single plugin record by identifier.
    pub async fn get_plugin(&self, plugin_id: String) -> Result<Option<PluginRecord>> {
        const QUERY: &str = "SELECT plugin_id, source, enabled, pinned, error_count, last_error,
                config_json, source_code, sha256, installed_at, updated_at
            FROM plugins WHERE plugin_id=?1";
        self.run(move |db| {
            Ok(db
                .query_row(QUERY, [plugin_id], |r| {
                    Ok(PluginRecord {
                        plugin_id: r.get(0)?,
                        source: r.get(1)?,
                        enabled: r.get::<_, i64>(2)? != 0,
                        pinned: r.get::<_, i64>(3)? != 0,
                        error_count: r.get(4)?,
                        last_error: r.get(5)?,
                        config_json: r.get(6)?,
                        source_code: r.get(7)?,
                        sha256: r.get(8)?,
                        installed_at: r.get(9)?,
                        updated_at: r.get(10)?,
                    })
                })
                .optional()?)
        })
        .await
    }

    /// List all persisted plugin records ordered by pin status then identifier.
    pub async fn list_plugins(&self) -> Result<Vec<PluginRecord>> {
        const QUERY: &str = "SELECT plugin_id, source, enabled, pinned, error_count, last_error,
                config_json, source_code, sha256, installed_at, updated_at
            FROM plugins ORDER BY pinned DESC, plugin_id ASC";
        self.run(|db| {
            let mut stmt = db.prepare(QUERY)?;
            let rows = stmt.query_map([], |r| {
                Ok(PluginRecord {
                    plugin_id: r.get(0)?,
                    source: r.get(1)?,
                    enabled: r.get::<_, i64>(2)? != 0,
                    pinned: r.get::<_, i64>(3)? != 0,
                    error_count: r.get(4)?,
                    last_error: r.get(5)?,
                    config_json: r.get(6)?,
                    source_code: r.get(7)?,
                    sha256: r.get(8)?,
                    installed_at: r.get(9)?,
                    updated_at: r.get(10)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Remove a plugin and its saved permissions.
    pub async fn delete_plugin(&self, plugin_id: String) -> Result<bool> {
        self.run(move |db| {
            let tx = db.transaction()?;
            tx.execute(
                "DELETE FROM plugin_permissions WHERE plugin_id=?1",
                [&plugin_id],
            )?;
            let deleted = tx.execute("DELETE FROM plugins WHERE plugin_id=?1", [&plugin_id])?;
            tx.commit()?;
            Ok(deleted > 0)
        })
        .await
    }

    /// Persist one permission decision for a plugin and optional scope.
    pub async fn set_plugin_permission(&self, record: PluginPermissionRecord) -> Result<()> {
        self.run(move |db| write_permission(db, &record)).await
    }

    /// Save all decisions from one permission action together with its audit event.
    pub async fn update_plugin_permissions(
        &self,
        records: Vec<PluginPermissionRecord>,
    ) -> Result<()> {
        self.run(move |db| {
            let tx = db.transaction()?;
            let mut audited = BTreeSet::new();
            for record in &records {
                write_permission(&tx, record)?;
                if audited.insert((&record.plugin_id, &record.permission)) {
                    write_audit(
                        &tx,
                        record.updated_at,
                        &record.plugin_id,
                        "permission",
                        "allowed",
                        &record.permission,
                    )?;
                }
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Consume an unused notification grant and record the local notice in one transaction.
    pub async fn consume_notification_grant(
        &self,
        plugin_id: String,
        timestamp: i64,
    ) -> Result<bool> {
        self.run(move |db| {
            let tx = db.transaction()?;
            let changed = tx.execute(
                "UPDATE plugin_permissions SET decision='deny', updated_at=?1
                 WHERE plugin_id=?2 AND permission='Notifications' AND scope='' AND decision='allow_once'",
                (timestamp, &plugin_id),
            )? != 0;
            if changed {
                write_audit(&tx, timestamp, &plugin_id, "Notifications", "allowed", "local_notice")?;
            }
            tx.commit()?;
            Ok(changed)
        }).await
    }

    /// Claim an unused scoped grant exactly once before dispatching an external operation.
    pub async fn reserve_plugin_grant(
        &self,
        plugin: String,
        permission: String,
        scope: String,
        timestamp: i64,
    ) -> Result<bool> {
        self.run(move |db| {
            let tx = db.transaction()?;
            let changed = tx.execute(
                "UPDATE plugin_permissions SET decision='deny', updated_at=?1
                 WHERE plugin_id=?2 AND permission=?3 AND scope=?4 AND decision='allow_once'",
                (timestamp, &plugin, &permission, &scope),
            )? != 0;
            if changed {
                write_audit(
                    &tx,
                    timestamp,
                    &plugin,
                    &permission,
                    "pending",
                    "one_time_grant_claimed",
                )?;
            }
            tx.commit()?;
            Ok(changed)
        })
        .await
    }

    /// List persisted permission decisions for a single plugin or all plugins.
    pub async fn list_plugin_permissions(
        &self,
        plugin_id: Option<String>,
    ) -> Result<Vec<PluginPermissionRecord>> {
        self.run(move |db| match plugin_id {
            Some(id) => {
                let mut stmt = db.prepare(
                    "SELECT plugin_id, permission, scope, decision, updated_at
                     FROM plugin_permissions WHERE plugin_id=?1 ORDER BY permission, scope",
                )?;
                let rows = stmt.query_map([id], |r| {
                    Ok(PluginPermissionRecord {
                        plugin_id: r.get(0)?,
                        permission: r.get(1)?,
                        scope: r.get(2)?,
                        decision: r.get(3)?,
                        updated_at: r.get(4)?,
                    })
                })?;
                Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
            }
            None => {
                let mut stmt = db.prepare(
                    "SELECT plugin_id, permission, scope, decision, updated_at
                     FROM plugin_permissions ORDER BY plugin_id, permission, scope",
                )?;
                let rows = stmt.query_map([], |r| {
                    Ok(PluginPermissionRecord {
                        plugin_id: r.get(0)?,
                        permission: r.get(1)?,
                        scope: r.get(2)?,
                        decision: r.get(3)?,
                        updated_at: r.get(4)?,
                    })
                })?;
                Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
            }
        })
        .await
    }

    /// Append one sanitized entry to the plugin activity audit log.
    pub async fn append_plugin_audit(
        &self,
        timestamp: i64,
        plugin_id: String,
        action: String,
        decision: String,
        target_summary: String,
    ) -> Result<i64> {
        self.run(move |db| {
            write_audit(
                db,
                timestamp,
                &plugin_id,
                &action,
                &decision,
                &target_summary,
            )
        })
        .await
    }

    /// Query plugin audit log entries newest first with optional filters.
    pub async fn list_plugin_audit(
        &self,
        plugin_id: Option<String>,
        decision_prefix: Option<String>,
        limit: u32,
    ) -> Result<Vec<PluginAuditEntry>> {
        let limit = i64::from(limit.clamp(1, 500));
        self.run(move |db| {
            let mut stmt = db.prepare(
                "SELECT id, timestamp, plugin_id, action, decision, target_summary
                 FROM plugin_audit_log
                 WHERE (?1 IS NULL OR plugin_id = ?1)
                   AND (?2 IS NULL OR decision LIKE ?2)
                 ORDER BY timestamp DESC, id DESC
                 LIMIT ?3",
            )?;
            let like = decision_prefix.map(|prefix| format!("{prefix}%"));
            let rows = stmt.query_map((plugin_id, like, limit), |r| {
                Ok(PluginAuditEntry {
                    id: r.get(0)?,
                    timestamp: r.get(1)?,
                    plugin_id: r.get(2)?,
                    action: r.get(3)?,
                    decision: r.get(4)?,
                    target_summary: r.get(5)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Clear persisted audit log entries.
    pub async fn clear_plugin_audit(&self) -> Result<usize> {
        self.run(|db| Ok(db.execute("DELETE FROM plugin_audit_log", [])?))
            .await
    }

    /// Commit a plugin's changed execution state together with its sanitized audit event.
    pub async fn update_plugin_status(
        &self,
        record: PluginRecord,
        action: String,
        decision: &'static str,
        summary: &'static str,
    ) -> Result<()> {
        self.run(move |db| {
            let tx = db.transaction()?;
            let changed = tx.execute(
                "UPDATE plugins SET enabled=?2, error_count=?3, last_error=?4, updated_at=?5 WHERE plugin_id=?1",
                (&record.plugin_id, i64::from(record.enabled), record.error_count, &record.last_error, record.updated_at),
            )?;
            if changed == 0 {
                return Err(rusqlite::Error::QueryReturnedNoRows.into());
            }
            write_audit(&tx, record.updated_at, &record.plugin_id, &action, decision, summary)?;
            tx.commit()?;
            Ok(())
        }).await
    }
}
