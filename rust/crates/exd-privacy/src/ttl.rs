//! Download and save media attached to incoming self-destructing messages.
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
};

use exd_proto::{Content, Download, File, Message, SelfDestruct};

const MAX_PENDING: usize = 128;
const EXPIRY_SECONDS: i64 = 600;

#[derive(Clone, PartialEq, Eq)]
struct Capture {
    chat_id: i64,
    message_id: i64,
    extension: &'static str,
    expires_at: i64,
}

/// A completed local transfer saved in the current account's media directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedMedia {
    /// Original chat.
    pub chat_id: i64,
    /// Original message.
    pub message_id: i64,
    /// Durable local copy.
    pub path: PathBuf,
}

pub(crate) struct Captures {
    tdlib_dir: PathBuf,
    destination: Option<PathBuf>,
    pending: HashMap<i32, Vec<Capture>>,
}
impl Captures {
    pub fn new(tdlib_dir: PathBuf) -> Self {
        Self {
            tdlib_dir,
            destination: None,
            pending: HashMap::new(),
        }
    }

    fn trim(&mut self, now: i64) {
        self.pending.retain(|_, entries| {
            entries.retain(|item| item.expires_at > now);
            !entries.is_empty()
        });
    }

    pub async fn on_message(
        &mut self,
        message: &Message,
        now: i64,
    ) -> io::Result<(Option<Download>, Vec<SavedMedia>)> {
        if message.is_outgoing
            || !matches!(
                message.self_destruct_type,
                Some(
                    SelfDestruct::Immediately
                        | SelfDestruct::Timer {
                            self_destruct_time: 1..
                        }
                )
            )
        {
            return Ok((None, Vec::new()));
        }
        let extension = match message.content {
            Content::Photo { .. } => "jpg",
            Content::Video { .. } => "mp4",
            _ => return Ok((None, Vec::new())),
        };
        let Some(file) = message.content.file().filter(|f| f.id > 0) else {
            return Ok((None, Vec::new()));
        };
        if !file.local.can_be_downloaded && !file.local.is_downloading_completed {
            return Ok((None, Vec::new()));
        }
        self.trim(now);
        if self.pending.values().map(Vec::len).sum::<usize>() >= MAX_PENDING {
            return Ok((None, Vec::new()));
        }
        let pending = self.pending.entry(file.id).or_default();
        let first = pending.is_empty();
        if !pending
            .iter()
            .any(|p| p.chat_id == message.chat_id && p.message_id == message.id)
        {
            pending.push(Capture {
                chat_id: message.chat_id,
                message_id: message.id,
                extension,
                expires_at: now.saturating_add(EXPIRY_SECONDS),
            });
        }
        if file.local.is_downloading_completed {
            Ok((None, self.on_file(file, now).await?))
        } else if first && !file.local.is_downloading_active {
            Ok((
                Some(Download {
                    priority: 32,
                    ..Download::whole(file.id)
                }),
                Vec::new(),
            ))
        } else {
            Ok((None, Vec::new()))
        }
    }

    pub async fn on_file(&mut self, file: &File, now: i64) -> io::Result<Vec<SavedMedia>> {
        self.trim(now);
        if !file.local.is_downloading_completed {
            return Ok(Vec::new());
        }
        let Some(jobs) = self.pending.get(&file.id).cloned() else {
            return Ok(Vec::new());
        };
        let root = self.tdlib_dir.clone();
        let source = PathBuf::from(&file.local.path);
        let dest = self.destination.clone();
        let saved = tokio::task::spawn_blocking(move || save_all(&root, &source, dest, jobs))
            .await
            .map_err(io::Error::other)??;
        self.pending.remove(&file.id);
        Ok(saved)
    }

    pub fn clear(&mut self) {
        self.pending.clear();
    }

    pub fn set_destination(&mut self, destination: Option<PathBuf>) {
        self.destination = destination;
    }
}

fn save_all(
    root: &Path,
    path: &Path,
    destination: Option<PathBuf>,
    jobs: Vec<Capture>,
) -> io::Result<Vec<SavedMedia>> {
    let root = root.canonicalize()?;
    let source = path.canonicalize()?;
    if !source.starts_with(&root) || !source.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "TTL media must come from this account's TDLib directory",
        ));
    }
    let account = root
        .parent()
        .ok_or_else(|| io::Error::other("missing account directory"))?;
    let dest = destination.unwrap_or_else(|| account.join("ttl-media"));
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(&dest) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        result => result?,
    }
    if !fs::symlink_metadata(&dest)?.file_type().is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "invalid TTL media directory",
        ));
    }

    jobs.into_iter()
        .map(|job| {
            let file = dest.join(format!(
                "{}-{}.{}",
                job.chat_id, job.message_id, job.extension
            ));
            if !file.exists() {
                let mut temp = tempfile::NamedTempFile::new_in(&dest)?;
                io::copy(&mut fs::File::open(&source)?, temp.as_file_mut())?;
                temp.as_file().sync_all()?;
                match temp.persist_noclobber(&file) {
                    Ok(_) => {}
                    Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error.error),
                }
            }
            if !fs::symlink_metadata(&file)?.file_type().is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "invalid TTL media target",
                ));
            }
            Ok(SavedMedia {
                chat_id: job.chat_id,
                message_id: job.message_id,
                path: file,
            })
        })
        .collect()
}
