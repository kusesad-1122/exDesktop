//! Migrate a database written using the original published Phase 1 schema.
use exd_core::{AppConfig, SettingsPreset};
use exd_store::{
    Deletion, MessageMetadata, PluginPermissionRecord, PluginRecord, PresetSource, RadarHit,
    Snapshot, Store,
};
use rusqlite::Connection;
use std::error::Error;

#[tokio::test]
async fn preserves_v1_archive_edits_and_fts() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("v1.db");
    {
        let v1 = Connection::open(&path)?;
        v1.execute_batch(include_str!("../src/v1.sql"))?;
        v1.execute_batch(
            "INSERT INTO accounts VALUES (1,'legacy','isolated');
             INSERT INTO message_archive(account_id,chat_id,message_id,sent_at,body,media)
                VALUES (1,42,200,100,'indexed retained','photo:10'),(1,42,300,101,'indexed live',NULL);
             INSERT INTO message_edits(account_id,chat_id,message_id,edited_at,body,media)
                VALUES (1,42,200,110,'old message','photo:9');
             INSERT INTO deleted_messages VALUES (1,42,200,120,1);",
        )?;
        let version: i64 = v1.pragma_query_value(None, "user_version", |row| row.get(0))?;
        assert_eq!(version, 1);
        println!("wrote schema v{version} with two archived rows, one deletion and one edit");
    }
    for _ in 0..2 {
        let store = Store::open(path.clone()).await?;
        let account = store.account(1, "legacy".into(), "isolated".into()).await?;
        let hits = account.search("indexed".into(), 10).await?;
        assert_eq!(hits.len(), 2);
        let deleted = hits
            .iter()
            .find(|m| m.id == 200)
            .ok_or("missing retained row")?;
        assert_eq!(deleted.snapshot.media.as_deref(), Some("photo:10"));
        assert_eq!(deleted.metadata, MessageMetadata::default());
        assert_eq!(deleted.deleted, Some((120, Deletion::AdminBatch)));
        assert!(deleted.has_edits);
        assert_eq!(account.edits(42, 200).await?[0].body, "old message");
    }
    let v3 = Connection::open(&path)?;
    let version: i64 = v3.pragma_query_value(None, "user_version", |row| row.get(0))?;
    assert_eq!(version, 3);
    let store = Store::open(path).await?;
    let account = store.account(1, "legacy".into(), "isolated".into()).await?;
    let metadata = MessageMetadata {
        sender_id: Some(9),
        topic_id: Some(2),
        reply_to_id: Some(200),
        edit_date: 0,
    };
    let value = Snapshot {
        at: 135,
        body: "new indexed topic".into(),
        media: None,
    };
    assert!(
        account
            .archive_with_metadata(42, 400, value, metadata)
            .await?
    );
    assert_eq!(
        account.search("topic".into(), 10).await?[0].metadata,
        metadata
    );
    println!(
        "reopened schema v{version} twice, preserved both FTS hits, deletion and edit; new v2 metadata indexed"
    );
    Ok(())
}

#[tokio::test]
async fn migrates_v2_to_v3_preserving_all_data_and_adding_plugins() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("v2.db");
    {
        let v2 = Connection::open(&path)?;
        v2.execute_batch(include_str!("../src/v1.sql"))?;
        v2.execute_batch(include_str!("../src/v2.sql"))?;
        let preset = SettingsPreset::capture("night".into(), &AppConfig::default()).export()?;
        v2.execute_batch(
            "INSERT INTO accounts VALUES (1,'primary','acct-1');
             INSERT INTO message_archive(account_id,chat_id,message_id,sent_at,body,media,sender_id,topic_id,reply_to_id,edit_date)
                VALUES (1,99,500,1000,'v2 retained alpha','photo:1',701,12,NULL,1050),
                       (1,99,501,1001,'v2 live beta',NULL,702,12,500,0);
             INSERT INTO message_edits(account_id,chat_id,message_id,edited_at,body,media)
                VALUES (1,99,500,1050,'v2 initial alpha','photo:0');
             INSERT INTO deleted_messages VALUES (1,99,500,1100,0);
             INSERT INTO hidden_topics VALUES (1,99,77);
             INSERT INTO radar_hits VALUES (1,99,501,'beta',1001);",
        )?;
        v2.execute(
            "INSERT INTO settings_presets VALUES (1,'night',0,?1)",
            [preset],
        )?;
        let version: i64 = v2.pragma_query_value(None, "user_version", |row| row.get(0))?;
        assert_eq!(version, 2);
    }

    for _ in 0..2 {
        let store = Store::open(path.clone()).await?;
        let account = store.account(1, "primary".into(), "acct-1".into()).await?;
        let hits = account.search("alpha".into(), 10).await?;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, 500);
        assert_eq!(hits[0].deleted, Some((1100, Deletion::Single)));
        assert!(hits[0].has_edits);
        assert_eq!(
            hits[0].metadata,
            MessageMetadata {
                sender_id: Some(701),
                topic_id: Some(12),
                reply_to_id: None,
                edit_date: 1050,
            }
        );
        let edits = account.edits(99, 500).await?;
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].body, "v2 initial alpha");
        assert_eq!(account.search("beta".into(), 10).await?.len(), 1);
        assert_eq!(account.hidden_topics(99).await?, vec![77]);
        assert_eq!(
            account.hits(99, 10).await?,
            vec![RadarHit {
                message_id: 501,
                keyword: "beta".into(),
                at: 1001,
            }]
        );
        assert_eq!(account.presets(PresetSource::Local).await?.len(), 1);
    }

    let migrated = Connection::open(&path)?;
    let version: i64 = migrated.pragma_query_value(None, "user_version", |row| row.get(0))?;
    assert_eq!(version, 3);
    drop(migrated);

    let store = Store::open(path).await?;
    store
        .upsert_plugin(PluginRecord {
            plugin_id: "word-calc".into(),
            source: "builtin".into(),
            enabled: true,
            pinned: true,
            error_count: 0,
            last_error: None,
            config_json: r#"{"show_badge":true}"#.into(),
            source_code: None,
            sha256: "abc123".into(),
            installed_at: 2000,
            updated_at: 2000,
        })
        .await?;
    store
        .set_plugin_permission(PluginPermissionRecord {
            plugin_id: "word-calc".into(),
            permission: "Network".into(),
            scope: "api.example.com".into(),
            decision: "deny".into(),
            updated_at: 2001,
        })
        .await?;
    store
        .append_plugin_audit(
            2002,
            "word-calc".into(),
            "hook:on_before_send".into(),
            "allowed".into(),
            "expression_evaluated".into(),
        )
        .await?;

    let plugins = store.list_plugins().await?;
    assert_eq!(plugins.len(), 1);
    assert_eq!(plugins[0].plugin_id, "word-calc");
    assert!(plugins[0].pinned);
    let perms = store
        .list_plugin_permissions(Some("word-calc".into()))
        .await?;
    assert_eq!(perms.len(), 1);
    assert_eq!(perms[0].decision, "deny");
    let audit = store
        .list_plugin_audit(Some("word-calc".into()), None, 10)
        .await?;
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].decision, "allowed");
    Ok(())
}
