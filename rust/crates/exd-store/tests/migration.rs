//! Migrate a database written using the original published Phase 1 schema.
use exd_store::{Deletion, MessageMetadata, Snapshot, Store};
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
    let v2 = Connection::open(&path)?;
    let version: i64 = v2.pragma_query_value(None, "user_version", |row| row.get(0))?;
    assert_eq!(version, 2);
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
