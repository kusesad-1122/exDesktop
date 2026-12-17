//! Tests use independent on-disk databases with real WAL writers.
use exd_core::{AppConfig, SettingsPreset};
use exd_store::{Deletion, PresetSource, RadarHit, Snapshot, Store};
use std::time::Duration;
type Result = std::result::Result<(), Box<dyn std::error::Error>>;

fn snap(body: &str, at: i64) -> Snapshot {
    Snapshot {
        at,
        body: body.into(),
        media: Some(format!("media-{at}")),
    }
}

#[tokio::test]
async fn retained_content_and_fts() -> Result {
    let temp = tempfile::tempdir()?;
    let db = Store::open(temp.path().join("db")).await?;
    let a = db.account(1, "first".into(), "one".into()).await?;
    let b = db.account(2, "second".into(), "two".into()).await?;
    assert!(db.account(3, "third".into(), "one".into()).await.is_err());
    for x in [&a, &b] {
        for id in 1..=4 {
            x.archive(-9, id, snap("initial", 1)).await?;
        }
        x.archive(-8, 1, snap("elsewhere", 1)).await?;
    }
    assert!(a.edit(-9, 1, snap("middle", 2)).await?);
    assert!(a.edit(-9, 1, snap("final 消息", 3)).await?);
    assert!(!a.edit(-9, 1, snap("final 消息", 3)).await?);
    let versions = a.edits(-9, 1).await?;
    assert_eq!(versions[0].media.as_deref(), Some("media-1"));
    assert_eq!(versions[1].body, "middle");
    assert_eq!(a.search("initial".into(), 10).await?.len(), 3);
    assert_eq!(
        a.mark_deleted(-9, vec![1, 1, 555], Deletion::Single, 4)
            .await?,
        1
    );
    assert_eq!(
        a.mark_deleted(-9, vec![2, 3], Deletion::AdminBatch, 5)
            .await?,
        2
    );
    assert_eq!(
        a.message(-9, 2).await?.expect("saved").deleted,
        Some((5, Deletion::AdminBatch))
    );
    assert_eq!(
        a.search("消息".into(), 10).await?[0].deleted,
        Some((4, Deletion::Single))
    );
    assert!(!a.edit(-9, 1, snap("late", 7)).await?);
    assert!(b.search("final".into(), 10).await?.is_empty());
    a.record_hit(
        -9,
        RadarHit {
            message_id: 1,
            keyword: "final".into(),
            at: 3,
        },
    )
    .await?;
    assert_eq!(a.purge_deleted(-9, Some(1)).await?, 1);
    assert!(a.hits(-9, 10).await?.is_empty() && a.edits(-9, 1).await?.is_empty());
    assert!(a.search("final".into(), 10).await?.is_empty());
    a.mark_deleted(-8, vec![1], Deletion::Single, 6).await?;
    assert_eq!(a.purge_deleted(-9, None).await?, 2);
    assert!(a.message(-8, 1).await?.is_some());
    assert_eq!(a.search("initial".into(), 10).await?.len(), 1);
    assert_eq!(b.search("initial".into(), 10).await?.len(), 4);
    a.mark_deleted(-9, vec![4], Deletion::Single, 8).await?;
    b.mark_deleted(-9, vec![4], Deletion::Single, 8).await?;
    a.archive(-7, 4, snap("same ID in another chat", 1)).await?;
    assert_eq!(a.purge_all_deleted().await?, 2);
    assert_eq!(a.purge_all_deleted().await?, 0);
    assert!(a.message(-7, 4).await?.is_some() && b.message(-9, 4).await?.is_some());
    assert!(a.message(-8, 1).await?.is_none() && a.message(-9, 4).await?.is_none());
    assert!(a.search("elsewhere".into(), 10).await?.is_empty());
    Ok(())
}
#[tokio::test]
async fn scoped_settings_survive_reopen() -> Result {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("db");
    let db = Store::open(path.clone()).await?;
    let a = db.account(1, "a".into(), "a".into()).await?;
    let b = db.account(2, "b".into(), "b".into()).await?;
    let hit = RadarHit {
        message_id: 1,
        at: 100,
        keyword: "word".into(),
    };
    for _ in 0..2 {
        a.hide_topic(-1, 50).await?;
        a.record_hit(-1, hit.clone()).await?;
    }
    let preset = SettingsPreset::capture("dark".into(), &AppConfig::default());
    for source in [PresetSource::Local, PresetSource::Synced] {
        a.save_preset(source, preset.clone()).await?;
        assert!(b.presets(source).await?.is_empty());
    }
    assert!(b.hits(-1, 10).await?.is_empty() && b.hidden_topics(-1).await?.is_empty());
    drop((a, b, db));
    let a = Store::open(path)
        .await?
        .account(1, "a".into(), "a".into())
        .await?;
    assert_eq!(a.hidden_topics(-1).await?, vec![50]);
    a.show_topic(-1, 50).await?;
    assert!(a.hidden_topics(-1).await?.is_empty());
    assert_eq!(a.hits(-1, 10).await?, vec![hit]);
    a.delete_preset(PresetSource::Local, preset.name.clone())
        .await?;
    assert!(a.presets(PresetSource::Local).await?.is_empty());
    assert_eq!(a.presets(PresetSource::Synced).await?, vec![preset]);
    Ok(())
}
#[tokio::test(flavor = "current_thread")]
async fn locked_writer_does_not_block_runtime() -> Result {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("db");
    let db = Store::open(path.clone()).await?;
    let conn = rusqlite::Connection::open(path)?;
    conn.execute_batch("BEGIN IMMEDIATE")?;
    let write = tokio::spawn(async move { db.account(1, "a".into(), "a".into()).await });
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!write.is_finished());
    conn.execute_batch("ROLLBACK")?;
    write.await??;
    Ok(())
}
