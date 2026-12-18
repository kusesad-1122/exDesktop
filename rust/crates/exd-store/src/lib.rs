//! Account-scoped storage. A single worker owns SQLite and its WAL connection.
mod messages;
mod plugins;
mod settings;
pub use messages::{Deletion, Message, MessageMetadata, Snapshot};
pub use plugins::{PluginAuditEntry, PluginPermissionRecord, PluginRecord};
use rusqlite::{Connection, TransactionBehavior};
pub use settings::{PresetSource, RadarHit};
use std::{path::PathBuf, thread, time::Duration};
use thiserror::Error;
use tokio::sync::{mpsc, oneshot};

/// An operation failed. Errors are delivered to the original caller.
#[derive(Debug, Error)]
pub enum Error {
    /// SQLite rejected the query or could not access the database.
    #[error(transparent)]
    Sql(#[from] rusqlite::Error),
    /// Preset failed validation.
    #[error(transparent)]
    Config(#[from] exd_core::ConfigError),
    /// Worker could not start.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// SQLite did not enable WAL.
    #[error("WAL is required")]
    Wal,
    /// Refuse to downgrade a newer database.
    #[error("unsupported store version {0}")]
    Version(i64),
    /// Worker exited.
    #[error("store is closed")]
    Closed,
}
type Result<T> = std::result::Result<T, Error>;
type Job = Box<dyn FnOnce(&mut Connection) + Send>;

fn connect(path: PathBuf) -> Result<Connection> {
    let mut db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(5))?;
    let mode: String = db.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
    if mode != "wal" {
        return Err(Error::Wal);
    }
    db.execute_batch("PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;")?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    match tx.pragma_query_value(None, "user_version", |r| r.get(0))? {
        0 => {
            tx.execute_batch(include_str!("v1.sql"))?;
            tx.execute_batch(include_str!("v2.sql"))?;
            tx.execute_batch(include_str!("v3.sql"))?;
        }
        1 => {
            tx.execute_batch(include_str!("v2.sql"))?;
            tx.execute_batch(include_str!("v3.sql"))?;
        }
        2 => tx.execute_batch(include_str!("v3.sql"))?,
        3 => {}
        v => return Err(Error::Version(v)),
    }
    tx.commit()?;
    Ok(db)
}

/// Clones share a FIFO of at most 64 pending operations. Dropping the last handle
/// drains accepted writes and releases the connection on the worker.
#[derive(Debug, Clone)]
pub struct Store(mpsc::Sender<Job>);

/// All queries are scoped to a single account.
#[derive(Debug, Clone)]
pub struct Account {
    store: Store,
    id: i64,
}

impl Store {
    /// Open a file-backed store and migrate it off the caller's thread.
    ///
    /// # Errors
    /// Returns initialization, schema or database errors.
    pub async fn open(path: PathBuf) -> Result<Self> {
        let (tx, mut rx) = mpsc::channel::<Job>(64);
        let (ready, init) = oneshot::channel();
        thread::Builder::new()
            .name("exd-sqlite".into())
            .spawn(move || match connect(path) {
                Ok(mut db) => {
                    let _ = ready.send(Ok(()));
                    while let Some(job) = rx.blocking_recv() {
                        job(&mut db)
                    }
                }
                Err(e) => {
                    let _ = ready.send(Err(e));
                }
            })?;
        init.await.map_err(|_| Error::Closed)??;
        Ok(Self(tx))
    }
    async fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (tx, rx) = oneshot::channel();
        self.0
            .send(Box::new(move |db| {
                let _ = tx.send(job(db));
            }))
            .await
            .map_err(|_| Error::Closed)?;
        rx.await.map_err(|_| Error::Closed)?
    }
    /// Register or update account metadata. A directory cannot serve two accounts.
    ///
    /// # Errors
    /// Fails on directory conflicts and storage errors.
    pub async fn account(&self, id: i64, label: String, data_dir: String) -> Result<Account> {
        const QUERY: &str = "INSERT INTO accounts
             VALUES (?1,?2,?3)
             ON CONFLICT(account_id)
             DO UPDATE SET label=excluded.label,data_dir=excluded.data_dir";
        self.run(move |db| {
            db.execute(QUERY, (id, label, data_dir))?;
            Ok(())
        })
        .await?;
        Ok(Account {
            store: self.clone(),
            id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn migration_and_pragmas() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("test.db");
        for _ in 0..2 {
            let store = Store::open(path.clone()).await?;
            const QUERY: &str = "SELECT journal_mode,synchronous,foreign_keys,timeout,user_version,sqlite_compileoption_used('ENABLE_FTS5')
             FROM pragma_journal_mode,pragma_synchronous,pragma_foreign_keys,pragma_busy_timeout,pragma_user_version";
            store
                .run(|db| {
                    let v: (String, i64, i64, i64, i64, i64) = db.query_row(QUERY, [], |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                        ))
                    })?;
                    println!("WAL, sync, FK, busy ms, schema, FTS5 = {v:?}");
                    assert_eq!(v, ("wal".into(), 1, 1, 5000, 3, 1));
                    Ok(())
                })
                .await?;
        }
        Connection::open(&path)?.execute_batch("PRAGMA user_version=4")?;
        assert!(matches!(Store::open(path).await, Err(Error::Version(4))));
        Ok(())
    }
}

/// Account information for the desktop account selector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountInfo {
    /// Local account index.
    pub id: i64,
    /// Display label, stored locally.
    pub label: String,
}

impl Store {
    /// List account labels ordered by their local account index.
    pub async fn accounts(&self) -> Result<Vec<AccountInfo>> {
        self.run(|db| {
            let mut q = db.prepare("SELECT account_id,label FROM accounts ORDER BY account_id")?;
            Ok(q.query_map([], |r| {
                Ok(AccountInfo {
                    id: r.get(0)?,
                    label: r.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }
}
