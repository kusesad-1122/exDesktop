//! Byte-budgeted decoded media and an account's persistent source files.
use std::{
    collections::HashMap,
    fs,
    hash::Hash,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// Exact current and peak charged bytes of a decoded cache.
#[derive(Debug, Clone, Copy, Default)]
pub struct MediaStats {
    /// Resident payload bytes currently charged.
    pub bytes: usize,
    /// Highest charged size observed during the cache lifetime.
    pub peak: usize,
    /// Current budget in bytes.
    pub limit: usize,
    /// Number of entries evicted by LRU pressure.
    pub evictions: u64,
}

struct Entry<T> {
    value: T,
    bytes: usize,
    last: u64,
}

/// A byte-bounded LRU. The caller charges the actual owned payload and texture bytes.
pub struct MediaCache<K, V> {
    entries: HashMap<K, Entry<V>>,
    clock: u64,
    stats: MediaStats,
}

impl<K: Eq + Hash + Clone, V> MediaCache<K, V> {
    /// Start with an empty cache capped at the given number of bytes.
    pub fn new(limit: usize) -> Self {
        Self {
            entries: HashMap::new(),
            clock: 0,
            stats: MediaStats {
                limit,
                ..MediaStats::default()
            },
        }
    }

    /// Read the exact accounting counters.
    pub fn stats(&self) -> MediaStats {
        self.stats
    }

    /// Find a value and move it to the head of the LRU.
    pub fn get(&mut self, key: &K) -> Option<&V> {
        self.clock += 1;
        let entry = self.entries.get_mut(key)?;
        entry.last = self.clock;
        Some(&entry.value)
    }

    /// Insert a value after removing enough cold entries to accommodate it.
    /// An oversized value is declined without disturbing the current cache.
    pub fn insert(&mut self, key: K, value: V, bytes: usize) -> bool {
        let bytes = bytes.max(1);
        if bytes > self.stats.limit {
            return false;
        }
        self.remove_internal(&key);
        self.evict_to(self.stats.limit - bytes);
        self.clock += 1;
        self.entries.insert(
            key,
            Entry {
                value,
                bytes,
                last: self.clock,
            },
        );
        self.stats.bytes += bytes;
        self.stats.peak = self.stats.peak.max(self.stats.bytes);
        true
    }

    /// Update the budget, evicting immediately when it is reduced.
    pub fn resize(&mut self, bytes: usize) {
        self.stats.limit = bytes;
        self.evict_to(bytes);
    }

    /// Retain only entries needed by the current view.
    pub fn trim_to_visible(&mut self, visible: impl Fn(&K) -> bool) {
        self.entries.retain(|key, entry| {
            let keep = visible(key);
            if !keep {
                self.stats.bytes -= entry.bytes;
            }
            keep
        });
    }

    /// Drop decoded payloads when the window leaves the foreground.
    pub fn trim_background(&mut self) {
        self.entries.clear();
        self.stats.bytes = 0;
    }

    /// Remove one specific key, for example when its playing surface closes.
    pub fn remove(&mut self, key: &K) {
        self.remove_internal(key);
    }

    fn remove_internal(&mut self, key: &K) {
        if let Some(entry) = self.entries.remove(key) {
            self.stats.bytes -= entry.bytes;
        }
    }

    fn evict_to(&mut self, limit: usize) {
        while self.stats.bytes > limit {
            let Some(key) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            self.remove_internal(&key);
            self.stats.evictions += 1;
        }
    }
}

/// The account-local, bounded cache of encoded media files.
pub struct DiskCache {
    root: PathBuf,
    budget: u64,
}

impl DiskCache {
    /// Open an account's cache at `accounts/<id>/media-cache/`.
    pub fn open(data: &Path, account: i64, budget: u64) -> io::Result<Self> {
        let root = data
            .join("accounts")
            .join(account.to_string())
            .join("media-cache");
        fs::create_dir_all(&root)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
        }
        let cache = Self { root, budget };
        cache.trim(cache.budget)?;
        Ok(cache)
    }

    /// Open a cached encoded file by the hash of the stable remote file ID.
    /// An access updates recency for the next eviction and application launch.
    pub fn get(&self, key: &str) -> io::Result<Option<PathBuf>> {
        let path = self.path(key)?;
        match fs::symlink_metadata(&path) {
            Ok(info) if info.file_type().is_file() => {
                fs::File::open(&path)?.set_modified(SystemTime::now())?;
                Ok(Some(path))
            }
            Ok(_) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid media cache entry",
            )),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Atomically store a downloaded file inside the account's disk budget.
    pub fn put(&self, key: &str, source: &Path) -> io::Result<Option<PathBuf>> {
        if let Some(path) = self.get(key)? {
            return Ok(Some(path));
        }
        let mut input = fs::File::open(source)?;
        let info = input.metadata()?;
        if !info.is_file() || info.len() > self.budget {
            return Ok(None);
        }
        self.trim(self.budget - info.len())?;
        let mut temp = tempfile::NamedTempFile::new_in(&self.root)?;
        let copied = io::copy(
            &mut io::Read::take(&mut input, info.len() + 1),
            temp.as_file_mut(),
        )?;
        if copied != info.len() {
            return Err(io::Error::other("encoded media changed during copy"));
        }
        temp.flush()?;
        temp.as_file().sync_all()?;
        let path = self.path(key)?;
        temp.persist(&path)?;
        Ok(Some(path))
    }

    /// Total encoded bytes currently stored in this account's cache.
    pub fn bytes(&self) -> io::Result<u64> {
        let mut total = 0u64;
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            if !entry.file_type()?.is_file()
                || !entry
                    .file_name()
                    .to_str()
                    .is_some_and(|key| self.path(key).is_ok())
            {
                continue;
            }
            total = total.saturating_add(entry.metadata()?.len());
        }
        Ok(total)
    }

    fn path(&self, key: &str) -> io::Result<PathBuf> {
        let (base, extension) = match key.split_once('.') {
            Some((base, extension))
                if !extension.is_empty()
                    && extension.len() <= 8
                    && extension.bytes().all(|byte| byte.is_ascii_alphanumeric()) =>
            {
                (base, Some(extension))
            }
            Some(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid media cache key",
                ));
            }
            None => (key, None),
        };
        if base.len() != 64 || !base.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid media cache key",
            ));
        }
        Ok(match extension {
            Some(extension) => self.root.join(format!("{base}.{extension}")),
            None => self.root.join(base),
        })
    }

    fn trim(&self, to: u64) -> io::Result<()> {
        let mut entries = Vec::new();
        let mut bytes = 0u64;
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            if !entry.file_type()?.is_file()
                || !entry
                    .file_name()
                    .to_str()
                    .is_some_and(|key| self.path(key).is_ok())
            {
                continue;
            }
            let info = entry.metadata()?;
            bytes = bytes.saturating_add(info.len());
            entries.push((
                info.modified().unwrap_or(UNIX_EPOCH),
                entry.path(),
                info.len(),
            ));
        }
        entries.sort_unstable_by(|left, right| (&left.0, &left.1).cmp(&(&right.0, &right.1)));
        for (_, path, size) in entries {
            if bytes <= to {
                break;
            }
            fs::remove_file(path)?;
            bytes -= size;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_byte_lru_refuses_oversized_entries() {
        let mut cache = MediaCache::new(18);
        assert!(cache.insert(1, 10, 9));
        assert!(cache.insert(2, 20, 7));
        assert_eq!(cache.get(&1), Some(&10));
        assert!(cache.insert(3, 30, 7));
        assert_eq!(cache.get(&2), None);
        assert!(!cache.insert(4, 40, 19));
        assert_eq!(cache.stats().bytes, 16);
        assert_eq!(cache.stats().peak, 16);
        cache.trim_to_visible(|&key| key == 1);
        assert_eq!(cache.stats().bytes, 9);
        cache.trim_background();
        assert_eq!(cache.stats().bytes, 0);
    }

    #[test]
    fn disk_evicts_by_access_and_isolates_accounts() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let source = temp.path().join("sample");
        fs::write(&source, [3u8; 30])?;
        let first = DiskCache::open(temp.path(), 1, 60)?;
        let other = DiskCache::open(temp.path(), 2, 60)?;
        let key = |c: char| c.to_string().repeat(64);
        first.put(&key('a'), &source)?;
        first.put(&key('b'), &source)?;
        other.put(&key('b'), &source)?;
        std::thread::sleep(std::time::Duration::from_millis(5));
        first.get(&key('a'))?;
        first.put(&key('c'), &source)?;
        assert!(first.get(&key('a'))?.is_some());
        assert!(first.get(&key('b'))?.is_none());
        assert!(other.get(&key('b'))?.is_some());
        Ok(())
    }

    #[test]
    fn disk_keys_allow_one_extension_and_reject_parent_paths() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let source = temp.path().join("clip");
        fs::write(&source, [7u8; 12])?;
        let cache = DiskCache::open(temp.path(), 9, 1024)?;
        let base = "a".repeat(64);
        let key = format!("{base}.mp4");
        let stored = cache
            .put(&key, &source)?
            .ok_or_else(|| io::Error::other("not stored"))?;
        assert!(stored.ends_with(format!("{base}.mp4")));
        assert!(cache.get("../escape").is_err());
        assert!(cache.get(&format!("{base}.mp4/../bad")).is_err());
        Ok(())
    }
}
