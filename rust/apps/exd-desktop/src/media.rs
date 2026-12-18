//! Bounded asynchronous media cache, native decoders and playback workers.
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

use exd_media::{
    AudioPlayer, DecodePool, DiskCache, Format, ImageSource, Limits, MediaCache, NativeFrame,
    VideoDecoder, Voice, release_memory,
};
use exd_proto::{File, StickerFormat};
use exd_ui::bridge::{
    AudioState, MediaAsk, MediaAsset, MediaControl, MediaData, MediaFile, MediaKind, MediaRole,
    MediaSave, MediaStatsReport, MediaSync, Update, VideoState,
};
use sha2::{Digest, Sha256};
use tokio::{sync::mpsc, task::JoinHandle};

const DISK_BUDGET: u64 = 256 * 1024 * 1024;
const DECODE_WORKERS: usize = 4;
const MIN_CACHE: usize = 64 * 1024;

type AssetKey = (i64, i64, MediaRole);
type CacheKey = (i64, String);

/// Commands accepted by the media service task.
pub(crate) enum ServiceCommand {
    /// Replace the visible media set and foreground policy.
    Sync(MediaSync),
    /// Control one video or voice transport.
    Control(MediaControl),
    /// Save a media file to the configured or default folder.
    Save(MediaSave),
    /// Stop workers and release every cached payload.
    Shutdown,
}

/// Cloneable sender used by the runtime, fixture and TDLib event pumps.
#[derive(Clone)]
pub(crate) struct MediaHandle {
    commands: mpsc::Sender<ServiceCommand>,
    files: mpsc::UnboundedSender<(i64, File)>,
}

impl MediaHandle {
    /// Queue one media operation without blocking the caller.
    pub async fn command(&self, command: ServiceCommand) {
        let _ = self.commands.send(command).await;
    }

    /// Forward one native TDLib file update into the service.
    pub fn file(&self, account: i64, file: File) {
        let _ = self.files.send((account, file));
    }
}

/// Running media service and its download request receiver.
pub(crate) struct Started {
    /// Cloneable request handle.
    pub handle: MediaHandle,
    /// TDLib file IDs the service needs downloaded.
    pub downloads: mpsc::UnboundedReceiver<(i64, i32)>,
    /// Service task joined during shutdown.
    pub joined: JoinHandle<()>,
}

/// Spawn the dedicated async media service and bounded blocking decode pool.
pub(crate) fn start(root: PathBuf, cache_bytes: usize, out: mpsc::Sender<Update>) -> Started {
    let (command_tx, command_rx) = mpsc::channel(256);
    let (file_tx, file_rx) = mpsc::unbounded_channel();
    let (download_tx, downloads) = mpsc::unbounded_channel();
    let (completion_tx, completion_rx) = mpsc::unbounded_channel();
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let service = MediaService {
        root,
        out,
        cache: MediaCache::new(cache_bytes.max(MIN_CACHE)),
        pool: DecodePool::new(DECODE_WORKERS),
        completion_tx,
        downloads_tx: download_tx,
        event_tx,
        asks: HashMap::new(),
        slots: HashMap::new(),
        previous_slots: HashMap::new(),
        desired_keys: HashSet::new(),
        in_flight: HashSet::new(),
        pending: VecDeque::new(),
        requested_downloads: HashSet::new(),
        active_video: None,
        active_audio: None,
        pending_play: None,
        save_folder: None,
        background: false,
        disk_bytes: HashMap::new(),
    };
    let joined = tokio::spawn(service.run(command_rx, file_rx, completion_rx, event_rx));
    Started {
        handle: MediaHandle {
            commands: command_tx,
            files: file_tx,
        },
        downloads,
        joined,
    }
}

struct PendingDecode {
    account: i64,
    key: String,
    ask: MediaAsk,
    role: MediaRole,
    file: MediaFile,
}

struct Completion {
    account: i64,
    key: String,
    result: Result<DecodeOutcome, String>,
}

struct DecodeOutcome {
    data: MediaData,
    disk_bytes: u64,
}

enum ServiceEvent {
    Frame {
        account: i64,
        message_id: i64,
        frame: Arc<NativeFrame>,
    },
    Ended {
        account: i64,
        message_id: i64,
    },
    Failed {
        account: i64,
        message_id: i64,
        reason: String,
    },
}

#[derive(Clone)]
struct VideoCtl {
    playing: bool,
    epoch: u64,
    position: Option<f64>,
    rate: f32,
    volume: f32,
    muted: bool,
    stop: bool,
}

struct VideoShared {
    state: Mutex<VideoCtl>,
    changed: Condvar,
}

impl VideoShared {
    fn new(start: f64, rate: f32, volume: f32, muted: bool) -> Self {
        Self {
            state: Mutex::new(VideoCtl {
                playing: true,
                epoch: 0,
                position: Some(start),
                rate,
                volume,
                muted,
                stop: false,
            }),
            changed: Condvar::new(),
        }
    }

    fn update(&self, change: impl FnOnce(&mut VideoCtl)) {
        if let Ok(mut state) = self.state.lock() {
            change(&mut state);
            drop(state);
            self.changed.notify_all();
        }
    }
}

struct ActiveVideo {
    account: i64,
    message_id: i64,
    duration: f64,
    shared: Arc<VideoShared>,
    audio: Option<AudioPlayer>,
    rate: f32,
    volume: f32,
    muted: bool,
    playing: bool,
    position: f64,
    frame_key: String,
    joined: JoinHandle<()>,
}

struct VideoStart {
    account: i64,
    message_id: i64,
    path: PathBuf,
    start: f64,
    rate: f32,
    volume: f32,
    muted: bool,
}

struct ActiveAudio {
    account: i64,
    message_id: i64,
    player: AudioPlayer,
    duration: f64,
    rate: f32,
    volume: f32,
    position: f64,
    playing: bool,
}

#[derive(Clone)]
enum PendingPlay {
    Video {
        account: i64,
        message_id: i64,
        start: f64,
        rate: f32,
        volume: f32,
        muted: bool,
    },
    Voice {
        account: i64,
        message_id: i64,
        start: f64,
        rate: f32,
    },
}

struct MediaService {
    root: PathBuf,
    out: mpsc::Sender<Update>,
    cache: MediaCache<CacheKey, MediaData>,
    pool: DecodePool,
    completion_tx: mpsc::UnboundedSender<Completion>,
    downloads_tx: mpsc::UnboundedSender<(i64, i32)>,
    event_tx: mpsc::UnboundedSender<ServiceEvent>,
    asks: HashMap<(i64, i64), MediaAsk>,
    slots: HashMap<AssetKey, (String, MediaFile)>,
    previous_slots: HashMap<AssetKey, String>,
    desired_keys: HashSet<CacheKey>,
    in_flight: HashSet<CacheKey>,
    pending: VecDeque<PendingDecode>,
    requested_downloads: HashSet<(i64, i32)>,
    active_video: Option<ActiveVideo>,
    active_audio: Option<ActiveAudio>,
    pending_play: Option<PendingPlay>,
    save_folder: Option<PathBuf>,
    background: bool,
    disk_bytes: HashMap<i64, u64>,
}

impl MediaService {
    async fn run(
        mut self,
        mut commands: mpsc::Receiver<ServiceCommand>,
        mut files: mpsc::UnboundedReceiver<(i64, File)>,
        mut completions: mpsc::UnboundedReceiver<Completion>,
        mut events: mpsc::UnboundedReceiver<ServiceEvent>,
    ) {
        loop {
            tokio::select! {
                biased;
                command = commands.recv() => match command {
                    Some(ServiceCommand::Shutdown) | None => break,
                    Some(ServiceCommand::Sync(sync)) => self.sync(sync).await,
                    Some(ServiceCommand::Control(control)) => self.control(control).await,
                    Some(ServiceCommand::Save(save)) => self.save(save),
                },
                update = files.recv() => {
                    if let Some((account, file)) = update {
                        self.file_event(account, file).await;
                    }
                }
                completion = completions.recv() => {
                    if let Some(completion) = completion {
                        self.completed(completion).await;
                    }
                }
                event = events.recv() => {
                    if let Some(event) = event {
                        self.event(event).await;
                    }
                }
            }
        }
        self.stop_video().await;
        self.active_audio = None;
        self.cache.trim_background();
        release_memory();
    }

    async fn sync(&mut self, sync: MediaSync) {
        let limit = sync.cache_bytes.max(MIN_CACHE);
        if limit != self.cache.stats().limit {
            self.cache.resize(limit);
        }
        self.save_folder = sync.save_folder;
        if !sync.foreground {
            self.background = true;
            self.asks.clear();
            self.slots.clear();
            self.previous_slots.clear();
            self.desired_keys.clear();
            self.pending.clear();
            self.requested_downloads.clear();
            self.stop_video().await;
            self.pause_voice().await;
            self.cache.trim_background();
            release_memory();
            self.publish_stats().await;
            return;
        }
        self.background = false;
        let account = sync.account;
        self.asks.clear();
        for ask in sync.visible {
            self.asks.insert((account, ask.message_id), ask);
        }
        let visible_video = self
            .active_video
            .as_ref()
            .map(|video| (video.account, video.message_id));
        if visible_video.is_some_and(|key| !self.asks.contains_key(&key)) {
            self.stop_video().await;
        }
        self.rebuild_slots().await;
    }

    async fn rebuild_slots(&mut self) {
        let mut next_slots = HashMap::new();
        let mut next_keys = HashSet::new();
        for (&(account, message_id), ask) in &self.asks {
            for &role in &ask.roles {
                let file = if role == MediaRole::Thumb {
                    ask.thumb.clone().unwrap_or_else(|| ask.primary.clone())
                } else {
                    ask.primary.clone()
                };
                let key = cache_key(ask, role);
                next_keys.insert((account, key.clone()));
                next_slots.insert((account, message_id, role), (key, file));
            }
        }
        if next_keys.is_empty() {
            self.cache.trim_to_visible(|_| false);
        } else {
            for (account, key) in &next_keys {
                let _ = self.cache.get(&(*account, key.clone()));
            }
        }
        let mut freshly_needed = Vec::new();
        for (&asset, (key, file)) in &next_slots {
            if self.previous_slots.get(&asset) != Some(key) {
                freshly_needed.push((asset, key.clone(), file.clone()));
            }
        }
        self.slots = next_slots;
        self.desired_keys = next_keys;
        self.previous_slots = self
            .slots
            .iter()
            .map(|(&asset, (key, _))| (asset, key.clone()))
            .collect();

        for (asset, key, file) in freshly_needed {
            let cache_key = (asset.0, key.clone());
            if let Some(data) = self.cache.get(&cache_key).cloned() {
                self.send_asset(asset, &key, data).await;
                continue;
            }
            if !self.in_flight.contains(&cache_key) {
                self.ensure_file_or_queue(asset, key, file).await;
            }
        }
        self.dispatch_pending().await;
        self.publish_stats().await;
    }

    async fn ensure_file_or_queue(&mut self, asset: AssetKey, key: String, file: MediaFile) {
        if let Some(path) = &file.local_path {
            let _ = path;
        } else if let Some(file_id) = file.file_id {
            let account = asset.0;
            if self.requested_downloads.insert((account, file_id)) {
                let _ = self.downloads_tx.send((account, file_id));
            }
            let total = file.size.max(0);
            send_update(
                &self.out,
                Update::MediaProgress {
                    account,
                    message_id: asset.1,
                    role: asset.2,
                    downloaded: file.downloaded,
                    total,
                    done: false,
                },
            )
            .await;
            return;
        } else {
            send_update(
                &self.out,
                Update::MediaError {
                    account: asset.0,
                    message_id: asset.1,
                    role: asset.2,
                    reason: "媒体文件不可用".into(),
                },
            )
            .await;
            return;
        }
        let Some(ask) = self.asks.get(&(asset.0, asset.1)).cloned() else {
            return;
        };
        let cache_key = (asset.0, key.clone());
        if !self.in_flight.insert(cache_key) {
            return;
        }
        self.pending.push_back(PendingDecode {
            account: asset.0,
            key,
            ask,
            role: asset.2,
            file,
        });
    }

    async fn dispatch_pending(&mut self) {
        while let Some(job) = self.pending.pop_front() {
            let cache_key = (job.account, job.key.clone());
            if self.background || !self.desired_keys.contains(&cache_key) {
                self.in_flight.remove(&cache_key);
                continue;
            }
            if !self.pool.available() {
                self.pending.push_front(job);
                break;
            }
            let root = self.root.clone();
            let PendingDecode {
                account,
                key,
                ask,
                role,
                file,
            } = job;
            let Some(handle) = self
                .pool
                .start(move || decode_job(root, account, ask, role, file))
            else {
                break;
            };
            let completion_tx = self.completion_tx.clone();
            tokio::spawn(async move {
                let result = match handle.await {
                    Ok(result) => result,
                    Err(error) => Err(format!("解码任务中断：{error}")),
                };
                let _ = completion_tx.send(Completion {
                    account,
                    key,
                    result,
                });
            });
        }
    }

    async fn completed(&mut self, completion: Completion) {
        let cache_key = (completion.account, completion.key.clone());
        self.in_flight.remove(&cache_key);
        self.dispatch_pending().await;
        if self.background || !self.desired_keys.contains(&cache_key) {
            return;
        }
        match completion.result {
            Ok(outcome) => {
                self.disk_bytes
                    .insert(completion.account, outcome.disk_bytes);
                let bytes = outcome.data.bytes();
                if self
                    .cache
                    .insert(cache_key.clone(), outcome.data.clone(), bytes)
                {
                    let assets: Vec<_> = self
                        .slots
                        .iter()
                        .filter(|((account, _, _), (key, _))| {
                            *account == completion.account && *key == completion.key
                        })
                        .map(|(&asset, _)| asset)
                        .collect();
                    for asset in assets {
                        self.send_asset(asset, &completion.key, outcome.data.clone())
                            .await;
                        self.maybe_start_pending(asset, &outcome.data).await;
                    }
                } else {
                    let assets: Vec<_> = self
                        .slots
                        .iter()
                        .filter(|((account, _, _), (key, _))| {
                            *account == completion.account && *key == completion.key
                        })
                        .map(|(&asset, _)| asset)
                        .collect();
                    for asset in assets {
                        send_update(
                            &self.out,
                            Update::MediaError {
                                account: asset.0,
                                message_id: asset.1,
                                role: asset.2,
                                reason: "媒体大小超过内存缓存上限".into(),
                            },
                        )
                        .await;
                    }
                }
            }
            Err(reason) => {
                tracing::warn!(key = %completion.key, "media decode failed: {reason}");
                let assets: Vec<_> = self
                    .slots
                    .iter()
                    .filter(|((account, _, _), (key, _))| {
                        *account == completion.account && *key == completion.key
                    })
                    .map(|(&asset, _)| asset)
                    .collect();
                for asset in assets {
                    send_update(
                        &self.out,
                        Update::MediaError {
                            account: asset.0,
                            message_id: asset.1,
                            role: asset.2,
                            reason: reason.clone(),
                        },
                    )
                    .await;
                }
            }
        }
        self.publish_stats().await;
    }

    async fn send_asset(&mut self, asset: AssetKey, _key: &str, data: MediaData) {
        let (width, height) = data.dimensions();
        let bytes = data.bytes();
        send_update(
            &self.out,
            Update::MediaAsset(MediaAsset {
                account: asset.0,
                message_id: asset.1,
                role: asset.2,
                data,
                width,
                height,
                bytes,
            }),
        )
        .await;
    }

    async fn maybe_start_pending(&mut self, asset: AssetKey, data: &MediaData) {
        let MediaData::Voice(voice) = data else {
            return;
        };
        let Some(PendingPlay::Voice {
            account,
            message_id,
            start,
            rate,
        }) = self.pending_play.clone()
        else {
            return;
        };
        if account == asset.0 && message_id == asset.1 && asset.2 == MediaRole::Voice {
            self.pending_play = None;
            self.start_voice(account, message_id, voice.clone(), start, rate)
                .await;
        }
    }

    async fn file_event(&mut self, account: i64, file: File) {
        let local = MediaFile {
            local_path: (!file.local.path.is_empty()).then(|| PathBuf::from(&file.local.path)),
            file_id: Some(file.id),
            unique_id: file.remote.as_ref().map(|remote| remote.unique_id.clone()),
            size: file.expected_size.max(file.size),
            downloaded: file.local.downloaded_size,
            downloadable: file.local.can_be_downloaded,
        };
        let mut progress = Vec::new();
        for (&(ask_account, message_id), ask) in &mut self.asks {
            if ask_account != account {
                continue;
            }
            if ask.primary.file_id == Some(file.id) {
                ask.primary = local.clone();
                progress.push((message_id, MediaRole::Full));
            }
            if let Some(thumb) = &mut ask.thumb
                && thumb.file_id == Some(file.id)
            {
                *thumb = local.clone();
                progress.push((message_id, MediaRole::Thumb));
            }
        }
        for (message_id, role) in progress {
            let done = file.local.is_downloading_completed;
            send_update(
                &self.out,
                Update::MediaProgress {
                    account,
                    message_id,
                    role,
                    downloaded: file.local.downloaded_size,
                    total: file.expected_size.max(file.size),
                    done,
                },
            )
            .await;
            if done {
                self.requested_downloads.remove(&(account, file.id));
            }
        }
        if file.local.is_downloading_completed {
            let pending_video = match self.pending_play.clone() {
                Some(PendingPlay::Video {
                    account: pending_account,
                    message_id,
                    start,
                    rate,
                    volume,
                    muted,
                }) if pending_account == account
                    && self
                        .asks
                        .get(&(account, message_id))
                        .and_then(|ask| ask.primary.file_id)
                        == Some(file.id) =>
                {
                    Some((message_id, start, rate, volume, muted))
                }
                _ => None,
            };
            if let Some((message_id, start, rate, volume, muted)) = pending_video
                && let Some(path) = local.local_path.clone()
            {
                self.pending_play = None;
                self.start_video(VideoStart {
                    account,
                    message_id,
                    path,
                    start,
                    rate,
                    volume,
                    muted,
                })
                .await;
            }
        }
        // A completed download changes the slot's local path without changing
        // its remote cache key, so re-evaluate every visible slot.
        self.previous_slots.clear();
        self.rebuild_slots().await;
    }

    async fn control(&mut self, control: MediaControl) {
        match control {
            MediaControl::PlayVideo {
                account,
                message_id,
                path,
                file_id,
                unique_id,
                start,
                rate,
                volume,
                muted,
            } => {
                let resolved = path.or_else(|| {
                    self.asks
                        .get(&(account, message_id))
                        .and_then(|ask| ask.primary.local_path.clone())
                });
                if let Some(path) = resolved {
                    self.pending_play = None;
                    self.start_video(VideoStart {
                        account,
                        message_id,
                        path,
                        start,
                        rate,
                        volume,
                        muted,
                    })
                    .await;
                } else {
                    self.pending_play = Some(PendingPlay::Video {
                        account,
                        message_id,
                        start,
                        rate,
                        volume,
                        muted,
                    });
                    if let Some(file_id) = file_id {
                        if self.requested_downloads.insert((account, file_id)) {
                            let _ = self.downloads_tx.send((account, file_id));
                        }
                    } else if unique_id.is_some() {
                        send_update(
                            &self.out,
                            Update::MediaError {
                                account,
                                message_id,
                                role: MediaRole::Poster,
                                reason: "视频尚未下载完成".into(),
                            },
                        )
                        .await;
                    }
                }
            }
            MediaControl::PauseVideo => {
                if let Some(video) = &mut self.active_video {
                    video.playing = false;
                    video.shared.update(|state| state.playing = false);
                    apply_video_audio(video, false, None);
                    let state = self.video_state();
                    send_update(&self.out, Update::VideoState(state)).await;
                }
            }
            MediaControl::ResumeVideo => {
                if let Some(video) = &mut self.active_video {
                    video.playing = true;
                    video.shared.update(|state| state.playing = true);
                    apply_video_audio(video, true, None);
                    let state = self.video_state();
                    send_update(&self.out, Update::VideoState(state)).await;
                }
            }
            MediaControl::SeekVideo {
                message_id,
                position,
            } => {
                if let Some(video) = &mut self.active_video
                    && video.message_id == message_id
                {
                    let position = position.clamp(0., video.duration.max(0.));
                    video.position = position;
                    video.shared.update(|state| {
                        state.position = Some(position);
                        state.epoch = state.epoch.wrapping_add(1);
                    });
                    apply_video_audio(video, video.playing, Some(position));
                    let state = self.video_state();
                    send_update(&self.out, Update::VideoState(state)).await;
                }
            }
            MediaControl::VideoRate { message_id, rate } => {
                if let Some(video) = &mut self.active_video
                    && video.message_id == message_id
                {
                    video.rate = rate.clamp(0.5, 2.0);
                    let value = video.rate;
                    video.shared.update(|state| state.rate = value);
                    apply_video_audio(video, video.playing, None);
                    let state = self.video_state();
                    send_update(&self.out, Update::VideoState(state)).await;
                }
            }
            MediaControl::VideoMute { message_id, muted } => {
                if let Some(video) = &mut self.active_video
                    && video.message_id == message_id
                {
                    video.muted = muted;
                    video.shared.update(|state| state.muted = muted);
                    apply_video_audio(video, video.playing, None);
                    let state = self.video_state();
                    send_update(&self.out, Update::VideoState(state)).await;
                }
            }
            MediaControl::VideoVolume { message_id, volume } => {
                if let Some(video) = &mut self.active_video
                    && video.message_id == message_id
                {
                    video.volume = volume.clamp(0., 1.);
                    let value = video.volume;
                    video.shared.update(|state| state.volume = value);
                    apply_video_audio(video, video.playing, None);
                    let state = self.video_state();
                    send_update(&self.out, Update::VideoState(state)).await;
                }
            }
            MediaControl::StopVideo => self.stop_video().await,
            MediaControl::PlayVoice {
                account,
                message_id,
                path,
                file_id,
                unique_id,
                start,
                rate,
                ..
            } => {
                let voice = self
                    .slots
                    .get(&(account, message_id, MediaRole::Voice))
                    .and_then(|(key, _)| self.cache.get(&(account, key.clone())))
                    .and_then(|data| match data {
                        MediaData::Voice(voice) => Some(voice.clone()),
                        _ => None,
                    });
                if let Some(voice) = voice {
                    self.pending_play = None;
                    self.start_voice(account, message_id, voice, start, rate)
                        .await;
                } else {
                    self.pending_play = Some(PendingPlay::Voice {
                        account,
                        message_id,
                        start,
                        rate,
                    });
                    if let Some(path) = path {
                        self.queue_voice_decode(account, message_id, path, unique_id)
                            .await;
                    } else if let Some(file_id) = file_id
                        && self.requested_downloads.insert((account, file_id))
                    {
                        let _ = self.downloads_tx.send((account, file_id));
                    }
                }
            }
            MediaControl::PauseVoice => self.pause_voice().await,
            MediaControl::ResumeVoice => self.resume_voice().await,
            MediaControl::SeekVoice {
                message_id,
                position,
            } => {
                if let Some(audio) = &mut self.active_audio
                    && audio.message_id == message_id
                {
                    audio.position = position.clamp(0., audio.duration.max(0.));
                    let playing = audio.playing;
                    let pos = audio.position;
                    let rate = audio.rate;
                    audio.player.apply(playing, Some(pos), rate, 1.0);
                    let state = audio_state(audio);
                    send_update(&self.out, Update::AudioState(state)).await;
                }
            }
            MediaControl::VoiceRate { message_id, rate } => {
                if let Some(audio) = &mut self.active_audio
                    && audio.message_id == message_id
                {
                    audio.rate = rate.clamp(1.0, 2.0);
                    let playing = audio.playing;
                    let pos = audio.position;
                    let value = audio.rate;
                    audio.player.apply(playing, Some(pos), value, 1.0);
                    let state = audio_state(audio);
                    send_update(&self.out, Update::AudioState(state)).await;
                }
            }
            MediaControl::StopVoice => self.stop_voice().await,
            MediaControl::StopAll => {
                self.stop_video().await;
                self.stop_voice().await;
                self.pending_play = None;
            }
        }
    }

    async fn queue_voice_decode(
        &mut self,
        account: i64,
        message_id: i64,
        path: PathBuf,
        unique_id: Option<String>,
    ) {
        let file = MediaFile {
            local_path: Some(path.clone()),
            file_id: None,
            unique_id: unique_id.or_else(|| Some(path.to_string_lossy().into_owned())),
            size: 0,
            downloaded: 0,
            downloadable: false,
        };
        let ask = MediaAsk {
            message_id,
            kind: MediaKind::Voice,
            width: 0,
            height: 0,
            duration: 0.,
            primary: file.clone(),
            thumb: None,
            roles: vec![MediaRole::Voice],
            sticker_size: 0,
        };
        let key = cache_key(&ask, MediaRole::Voice);
        let cache_key = (account, key.clone());
        if self.cache.get(&cache_key).is_some() {
            return;
        }
        self.asks.insert((account, message_id), ask.clone());
        self.slots.insert(
            (account, message_id, MediaRole::Voice),
            (key.clone(), file.clone()),
        );
        self.desired_keys.insert(cache_key.clone());
        if self.in_flight.insert(cache_key) {
            self.pending.push_back(PendingDecode {
                account,
                key,
                ask,
                role: MediaRole::Voice,
                file,
            });
        }
        self.dispatch_pending().await;
    }

    async fn start_video(&mut self, start_request: VideoStart) {
        let VideoStart {
            account,
            message_id,
            path,
            start,
            rate,
            volume,
            muted,
        } = start_request;
        self.stop_video().await;
        let rate = rate.clamp(0.5, 2.0);
        let volume = volume.clamp(0., 1.);
        let duration = self
            .asks
            .get(&(account, message_id))
            .map_or(3., |ask| ask.duration);
        let shared = Arc::new(VideoShared::new(start, rate, volume, muted));
        let event_tx = self.event_tx.clone();
        let video_path = path.clone();
        let video_shared = shared.clone();
        let joined = tokio::task::spawn_blocking(move || {
            video_worker(account, message_id, video_path, video_shared, event_tx);
        });
        let mut audio = AudioPlayer::open(&path).ok();
        if let Some(player) = &mut audio {
            player.apply(true, Some(start), rate, if muted { 0. } else { volume });
        }
        self.active_video = Some(ActiveVideo {
            account,
            message_id,
            duration,
            shared,
            audio,
            rate,
            volume,
            muted,
            playing: true,
            position: start,
            frame_key: format!("video-frame:{message_id}"),
            joined,
        });
        self.dispatch_pending().await;
        let state = self.video_state();
        send_update(&self.out, Update::VideoState(state)).await;
        self.publish_stats().await;
    }

    fn video_state(&self) -> VideoState {
        if let Some(video) = &self.active_video {
            VideoState {
                account: video.account,
                message_id: video.message_id,
                playing: video.playing,
                position: video.position,
                duration: video.duration,
                rate: video.rate,
                volume: video.volume,
                muted: video.muted,
            }
        } else {
            VideoState {
                account: 0,
                message_id: 0,
                playing: false,
                position: 0.,
                duration: 0.,
                rate: 1.,
                volume: 1.,
                muted: false,
            }
        }
    }

    async fn stop_video(&mut self) {
        let Some(mut video) = self.active_video.take() else {
            return;
        };
        let account = video.account;
        let message_id = video.message_id;
        let duration = video.duration;
        let rate = video.rate;
        let volume = video.volume;
        let muted = video.muted;
        let position = video.position;
        let frame_key = video.frame_key.clone();
        video.shared.update(|state| state.stop = true);
        if let Some(audio) = &mut video.audio {
            audio.apply(false, None, 1., 0.);
        }
        let _ = video.joined.await;
        self.cache.remove(&(account, frame_key));
        send_update(
            &self.out,
            Update::VideoState(VideoState {
                account,
                message_id,
                playing: false,
                position,
                duration,
                rate,
                volume,
                muted,
            }),
        )
        .await;
        self.publish_stats().await;
    }

    async fn start_voice(
        &mut self,
        account: i64,
        message_id: i64,
        voice: Arc<Voice>,
        start: f64,
        rate: f32,
    ) {
        if self
            .active_audio
            .as_ref()
            .is_some_and(|audio| audio.account != account || audio.message_id != message_id)
        {
            self.stop_voice().await;
        }
        let rate = rate.clamp(1.0, 2.0);
        let duration = voice.duration();
        let player = match AudioPlayer::from_voice(&voice) {
            Ok(player) => player,
            Err(error) => {
                send_update(
                    &self.out,
                    Update::MediaError {
                        account,
                        message_id,
                        role: MediaRole::Voice,
                        reason: format!("音频输出失败：{error}"),
                    },
                )
                .await;
                return;
            }
        };
        let mut audio = ActiveAudio {
            account,
            message_id,
            player,
            duration,
            rate,
            volume: 1.,
            position: start.clamp(0., duration.max(0.)),
            playing: true,
        };
        audio
            .player
            .apply(true, Some(audio.position), audio.rate, audio.volume);
        let state = audio_state(&audio);
        self.active_audio = Some(audio);
        send_update(&self.out, Update::AudioState(state)).await;
        self.publish_stats().await;
    }

    async fn pause_voice(&mut self) {
        if let Some(audio) = &mut self.active_audio {
            audio.playing = false;
            let state = audio_state(audio);
            audio
                .player
                .apply(false, Some(state.position), state.rate, 1.);
            send_update(&self.out, Update::AudioState(state)).await;
        }
    }

    async fn resume_voice(&mut self) {
        if let Some(audio) = &mut self.active_audio {
            audio.playing = true;
            let state = audio_state(audio);
            audio
                .player
                .apply(true, Some(state.position), state.rate, 1.);
            send_update(&self.out, Update::AudioState(state)).await;
        }
    }

    async fn stop_voice(&mut self) {
        if let Some(mut audio) = self.active_audio.take() {
            audio.playing = false;
            audio.player.apply(false, None, 1., 0.);
            let state = audio_state(&audio);
            send_update(&self.out, Update::AudioState(state)).await;
            self.publish_stats().await;
        }
    }

    async fn event(&mut self, event: ServiceEvent) {
        match event {
            ServiceEvent::Frame {
                account,
                message_id,
                frame,
            } => {
                let active = self.active_video.as_ref().is_some_and(|video| {
                    video.account == account && video.message_id == message_id
                });
                if !active {
                    return;
                }
                if let Some(video) = &mut self.active_video {
                    video.position = frame.info.pts;
                }
                let frame_key = format!("video-frame:{message_id}");
                let bytes = usize::try_from(frame.info.bytes).unwrap_or(usize::MAX);
                self.cache
                    .insert((account, frame_key), MediaData::Frame(frame.clone()), bytes);
                send_update(
                    &self.out,
                    Update::VideoFrame {
                        account,
                        message_id,
                        frame,
                    },
                )
                .await;
            }
            ServiceEvent::Ended {
                account,
                message_id,
            } => {
                let matches = self.active_video.as_ref().is_some_and(|video| {
                    video.account == account && video.message_id == message_id
                });
                if !matches {
                    return;
                }
                if let Some(video) = &mut self.active_video {
                    video.playing = false;
                    video.position = video.duration;
                    if let Some(audio) = &mut video.audio {
                        audio.apply(false, None, 1., 0.);
                    }
                    let state = VideoState {
                        account: video.account,
                        message_id: video.message_id,
                        playing: false,
                        position: video.duration,
                        duration: video.duration,
                        rate: video.rate,
                        volume: video.volume,
                        muted: video.muted,
                    };
                    send_update(&self.out, Update::VideoState(state)).await;
                }
            }
            ServiceEvent::Failed {
                account,
                message_id,
                reason,
            } => {
                if let Some(video) = &mut self.active_video
                    && video.account == account
                    && video.message_id == message_id
                {
                    video.playing = false;
                }
                send_update(
                    &self.out,
                    Update::MediaError {
                        account,
                        message_id,
                        role: MediaRole::Poster,
                        reason,
                    },
                )
                .await;
            }
        }
    }

    fn save(&self, save: MediaSave) {
        let source = save.source.or_else(|| {
            self.asks
                .get(&(save.account, save.message_id))
                .and_then(|ask| ask.primary.local_path.clone())
        });
        let folder = self
            .save_folder
            .clone()
            .or_else(dirs::download_dir)
            .or_else(|| dirs::home_dir().map(|home| home.join("Downloads")));
        let out = self.out.clone();
        tokio::spawn(async move {
            let destination =
                tokio::task::spawn_blocking(move || save_file(source, folder, save.file_name))
                    .await;
            match destination {
                Ok(Ok(path)) => {
                    let _ = out.send(Update::SavedMedia(path)).await;
                }
                _ => {
                    let _ = out.send(Update::Status("保存媒体失败".into())).await;
                }
            }
        });
    }

    async fn publish_stats(&mut self) {
        let stats = self.cache.stats();
        let report = MediaStatsReport {
            bytes: stats.bytes,
            peak: stats.peak,
            limit: stats.limit,
            evictions: stats.evictions,
            disk_bytes: self.disk_bytes.values().copied().sum(),
            active_video: u8::from(self.active_video.is_some()),
            active_audio: self.active_audio.is_some(),
            background: self.background,
        };
        send_update(&self.out, Update::MediaStats(report)).await;
    }
}

async fn send_update(out: &mpsc::Sender<Update>, update: Update) {
    let _ = out.send(update).await;
}

fn apply_video_audio(video: &mut ActiveVideo, playing: bool, seek: Option<f64>) {
    if let Some(audio) = &mut video.audio {
        let volume = if video.muted { 0. } else { video.volume };
        audio.apply(playing, seek.or(Some(video.position)), video.rate, volume);
    }
}

fn audio_state(audio: &ActiveAudio) -> AudioState {
    AudioState {
        account: audio.account,
        message_id: audio.message_id,
        playing: audio.playing,
        position: audio.position,
        duration: audio.duration,
        rate: audio.rate,
    }
}

fn video_worker(
    account: i64,
    message_id: i64,
    path: PathBuf,
    shared: Arc<VideoShared>,
    out: mpsc::UnboundedSender<ServiceEvent>,
) {
    let mut decoder: Option<VideoDecoder> = None;
    let mut last_epoch = u64::MAX;
    let mut last_pts = 0.;
    let mut deadline = Instant::now();
    loop {
        let Ok(guard) = shared.state.lock() else {
            break;
        };
        if guard.stop {
            break;
        }
        if !guard.playing {
            let _ = shared
                .changed
                .wait_timeout(guard, Duration::from_millis(40));
            continue;
        }
        if guard.epoch != last_epoch {
            let position = guard.position.unwrap_or(last_pts).max(0.);
            let epoch = guard.epoch;
            drop(guard);
            match VideoDecoder::open(&path, position) {
                Ok(opened) => {
                    decoder = Some(opened);
                    last_pts = position;
                    last_epoch = epoch;
                    deadline = Instant::now();
                }
                Err(error) => {
                    let _ = out.send(ServiceEvent::Failed {
                        account,
                        message_id,
                        reason: format!("视频解码失败：{error}"),
                    });
                    break;
                }
            }
            continue;
        }
        let now = Instant::now();
        if now < deadline {
            let _ = shared
                .changed
                .wait_timeout(guard, deadline.saturating_duration_since(now));
            continue;
        }
        let rate = guard.rate.clamp(0.5, 2.0);
        drop(guard);
        let Some(active) = decoder.as_mut() else {
            continue;
        };
        match active.next(last_pts + 0.001) {
            Ok(Some(frame)) => {
                let stopped = match shared.state.lock() {
                    Ok(state) => state.stop,
                    Err(_) => true,
                };
                if stopped {
                    break;
                }
                last_pts = frame.info.pts;
                let frame = Arc::new(frame);
                if out
                    .send(ServiceEvent::Frame {
                        account,
                        message_id,
                        frame,
                    })
                    .is_err()
                {
                    break;
                }
                deadline = Instant::now() + Duration::from_secs_f64((1.0 / 24.0) / f64::from(rate));
            }
            Ok(None) => {
                let _ = out.send(ServiceEvent::Ended {
                    account,
                    message_id,
                });
                break;
            }
            Err(error) => {
                let _ = out.send(ServiceEvent::Failed {
                    account,
                    message_id,
                    reason: format!("视频解码失败：{error}"),
                });
                break;
            }
        }
    }
}

fn cache_key(ask: &MediaAsk, role: MediaRole) -> String {
    let file = if role == MediaRole::Thumb {
        ask.thumb.as_ref().unwrap_or(&ask.primary)
    } else {
        &ask.primary
    };
    let source = source_key(file);
    match role {
        MediaRole::Thumb => format!("{source}|thumb"),
        MediaRole::Full => match ask.kind {
            MediaKind::Animation => format!("{source}|animation|512"),
            _ => format!("{source}|full|960"),
        },
        MediaRole::Original => format!("{source}|original|1600"),
        MediaRole::Sticker => {
            format!("{source}|sticker|{}", ask.sticker_size.clamp(64, 320))
        }
        MediaRole::Poster => format!("{source}|poster"),
        MediaRole::Voice => format!("{source}|voice"),
    }
}

fn source_key(file: &MediaFile) -> String {
    if let Some(unique) = &file.unique_id {
        return format!("u:{unique}");
    }
    if let Some(path) = &file.local_path {
        return format!("p:{}", path.display());
    }
    if let Some(id) = file.file_id {
        return format!("f:{id}");
    }
    "missing".into()
}

fn decode_job(
    root: PathBuf,
    account: i64,
    ask: MediaAsk,
    role: MediaRole,
    file: MediaFile,
) -> Result<DecodeOutcome, String> {
    let source = file
        .local_path
        .clone()
        .ok_or_else(|| "媒体文件尚未下载".to_owned())?;
    let disk_key = disk_key_for(&file, &source);
    let cached = DiskCache::open(&root, account, DISK_BUDGET).map_err(|error| error.to_string())?;
    let path = match cached.get(&disk_key) {
        Ok(Some(path)) => path,
        _ => cached
            .put(&disk_key, &source)
            .map_err(|error| error.to_string())?
            .unwrap_or(source),
    };
    let disk_bytes = cached.bytes().unwrap_or(0);
    let data = match role {
        MediaRole::Voice => {
            let voice = Voice::decode(&path).map_err(|error| error.to_string())?;
            MediaData::Voice(Arc::new(voice))
        }
        MediaRole::Poster => {
            let mut decoder = VideoDecoder::open(&path, 0.).map_err(|error| error.to_string())?;
            let frame = decoder
                .next(0.)
                .map_err(|error| error.to_string())?
                .ok_or_else(|| "视频没有可解码帧".to_owned())?;
            MediaData::Frame(Arc::new(frame))
        }
        MediaRole::Thumb => {
            let image = ImageSource::decode(&path, Format::Raster, 220, Limits::default())
                .map_err(|error| error.to_string())?;
            MediaData::Image(Arc::new(image))
        }
        MediaRole::Full => {
            let (format, size) = match ask.kind {
                MediaKind::Animation => {
                    let format = if is_tgs(&path) {
                        Format::Tgs
                    } else {
                        Format::Raster
                    };
                    (format, 512)
                }
                _ => (Format::Raster, 960),
            };
            let image = ImageSource::decode(&path, format, size, Limits::default())
                .map_err(|error| error.to_string())?;
            MediaData::Image(Arc::new(image))
        }
        MediaRole::Original => {
            let image = ImageSource::decode(&path, Format::Raster, 1600, Limits::default())
                .map_err(|error| error.to_string())?;
            MediaData::Image(Arc::new(image))
        }
        MediaRole::Sticker => {
            let format = match ask.kind {
                MediaKind::Sticker(StickerFormat::Tgs) => Format::Tgs,
                MediaKind::Sticker(StickerFormat::Webm | StickerFormat::Other) => {
                    return Err("视频贴纸格式尚未启用".into());
                }
                _ => {
                    if is_tgs(&path) {
                        Format::Tgs
                    } else {
                        Format::Raster
                    }
                }
            };
            let size = ask.sticker_size.clamp(64, 320);
            let image = ImageSource::decode(&path, format, size, Limits::default())
                .map_err(|error| error.to_string())?;
            MediaData::Image(Arc::new(image))
        }
    };
    Ok(DecodeOutcome { data, disk_bytes })
}

fn is_tgs(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("tgs"))
}

fn sha256_hex(value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    let mut output = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(output, "{byte:02x}");
    }
    output
}

fn disk_key_for(file: &MediaFile, source: &Path) -> String {
    let base = sha256_hex(&source_key(file));
    let extension = source
        .extension()
        .and_then(|extension| extension.to_str())
        .filter(|extension| {
            !extension.is_empty()
                && extension.len() <= 8
                && extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
        });
    match extension {
        Some(extension) => format!("{base}.{extension}"),
        None => base,
    }
}

fn save_file(
    source: Option<PathBuf>,
    folder: Option<PathBuf>,
    file_name: String,
) -> io::Result<PathBuf> {
    let source = source.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing source"))?;
    let folder = folder.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing folder"))?;
    fs::create_dir_all(&folder)?;
    let name = Path::new(&file_name)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("media.bin")
        .replace(['/', '\\', '\0'], "_");
    let original = Path::new(&name);
    let stem = original
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("media");
    let extension = original
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| format!(".{value}"))
        .unwrap_or_default();
    let mut destination = folder.join(&name);
    for index in 1..10_000 {
        if !destination.exists() {
            break;
        }
        destination = folder.join(format!("{stem} ({index}){extension}"));
    }
    let mut input = fs::File::open(&source)?;
    let mut temp = tempfile::NamedTempFile::new_in(&folder)?;
    io::copy(&mut input, temp.as_file_mut())?;
    temp.as_file_mut().flush()?;
    temp.as_file().sync_all()?;
    temp.persist(&destination).map_err(|error| error.error)?;
    Ok(destination)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_file_preserves_bytes_and_avoids_overwrite() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let source = temp.path().join("photo.jpg");
        let folder = temp.path().join("saved");
        fs::write(&source, [11u8, 22, 33, 44])?;
        let first = save_file(
            Some(source.clone()),
            Some(folder.clone()),
            "周末 photo.jpg".into(),
        )?;
        let second = save_file(Some(source), Some(folder), "周末 photo.jpg".into())?;
        assert_eq!(
            first.file_name().and_then(|name| name.to_str()),
            Some("周末 photo.jpg")
        );
        assert_eq!(
            second.file_name().and_then(|name| name.to_str()),
            Some("周末 photo (1).jpg")
        );
        assert_eq!(fs::read(first)?, vec![11, 22, 33, 44]);
        Ok(())
    }

    #[test]
    fn disk_cache_key_preserves_only_safe_extension() {
        let file = MediaFile {
            unique_id: Some("remote-photo".into()),
            ..MediaFile::default()
        };
        let key = disk_key_for(&file, Path::new("/tmp/photo.JPEG"));
        assert!(key.starts_with(&sha256_hex("u:remote-photo")));
        assert!(key.ends_with(".JPEG"));
        let unsafe_extension = disk_key_for(&file, Path::new("/tmp/photo.a/b"));
        assert!(!unsafe_extension.contains('.'));
    }
}
