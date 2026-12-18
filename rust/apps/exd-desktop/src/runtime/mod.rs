//! Own the persistent configuration, account tasks and optional local proxy.
mod account;

use exd_core::{AppConfig, Privacy};
use exd_plugins::PluginEngine;
use exd_proto::{ApiCredentials, MtprotoProxy, TdSession};
use exd_store::Store;
use exd_tgws::{Gateway, Proxy, Secret, Summary};
use exd_ui::bridge::{Login, Request, Update};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
};

use crate::Result;
use crate::media::{MediaHandle, ServiceCommand};
use crate::plugins::{self, Worker};

#[derive(Clone, PartialEq, Eq)]
struct Preferences {
    privacy: Privacy,
    proxy: Option<MtprotoProxy>,
    save_folder: Option<PathBuf>,
    credentials: Option<ApiCredentials>,
}

impl Preferences {
    fn media_folder(&self, id: i64) -> Option<PathBuf> {
        self.save_folder
            .as_ref()
            .map(|path| path.join(format!("account-{id}")).join("ttl-media"))
    }
}

struct LocalProxy {
    endpoint: MtprotoProxy,
    stop: oneshot::Sender<()>,
    joined: JoinHandle<std::io::Result<Summary>>,
}
impl LocalProxy {
    async fn start(
        config: &mut AppConfig,
    ) -> std::result::Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let secret = match config.credentials.proxy_secret.as_deref() {
            Some(value) => Secret::parse(value)?,
            None => Secret::generate()?,
        };
        let proxy = Proxy::bind(
            config.settings.proxy.clone(),
            secret.clone(),
            Gateway::default(),
        )
        .await?;
        // Save the chosen secret and port, including fallback when 1443 is busy.
        let addr = proxy.address()?;
        config.credentials.proxy_secret = Some(secret.expose_hex());
        config.settings.proxy.port = addr.port();
        let endpoint = MtprotoProxy::new(
            addr.ip().to_string(),
            addr.port(),
            secret.password(config.settings.proxy.fake_tls_domain.as_deref()),
        )?;
        let (stop, exit) = oneshot::channel();
        let joined = tokio::spawn(proxy.run(async {
            let _ = exit.await;
        }));
        Ok(Self {
            endpoint,
            stop,
            joined,
        })
    }

    async fn close(self) -> Result {
        let _ = self.stop.send(());
        self.joined.await??;
        Ok(())
    }
}

struct Slot {
    inbox: mpsc::Sender<Request>,
    close: oneshot::Sender<()>,
    joined: JoinHandle<()>,
}

struct Runtime {
    root: PathBuf,
    store: Store,
    config: AppConfig,
    accounts: BTreeMap<i64, Slot>,
    prefer_phone: BTreeSet<i64>,
    out: mpsc::Sender<Update>,
    active: watch::Sender<i64>,
    preferences: watch::Sender<Preferences>,
    keys_tx: mpsc::Sender<ApiCredentials>,
    proxy: Option<LocalProxy>,
    media: MediaHandle,
    plugins: Worker,
}

pub(crate) async fn run(
    root: PathBuf,
    config: AppConfig,
    mut requests: mpsc::Receiver<Request>,
    out: mpsc::Sender<Update>,
) -> Result {
    let store = Store::open(root.join("store.sqlite3")).await?;
    let mut engine =
        PluginEngine::open(store.clone(), root.clone(), config.settings.plugins.clone()).await?;
    let (host_sender, mut host_chat) = mpsc::channel::<exd_ui::bridge::HostChatRequest>(16);
    engine.set_host_adapter(std::sync::Arc::new(
        crate::plugin_host::DesktopHostAdapter::live(out.clone(), host_sender)?,
    ));
    let plugins = Worker::start(
        engine,
        config.settings.plugins.clone(),
        config.settings.privacy.streamer_mode,
        out.clone(),
    )
    .await;
    let initial = store
        .accounts()
        .await?
        .first()
        .map_or(1, |account| account.id);
    let (active, _) = watch::channel(initial);
    let (keys_tx, mut keys_rx) = mpsc::channel::<ApiCredentials>(8);
    let resolved_keys = crate::login::resolve_credentials(&config.credentials);
    let (preferences, _) = watch::channel(Preferences {
        privacy: config.settings.privacy.clone(),
        proxy: None,
        save_folder: config.save_folder.clone(),
        credentials: resolved_keys,
    });
    let cache_bytes = usize::try_from(config.settings.media_cache_mib)
        .unwrap_or(64)
        .saturating_mul(1024 * 1024);
    let crate::media::Started {
        handle: media,
        mut downloads,
        joined: media_joined,
    } = crate::media::start(root.clone(), cache_bytes, out.clone());
    let mut app = Runtime {
        root,
        store,
        config,
        accounts: BTreeMap::new(),
        prefer_phone: BTreeSet::new(),
        out,
        active,
        preferences,
        keys_tx,
        proxy: None,
        media: media.clone(),
        plugins,
    };
    app.select(initial).await?;
    if app.config.settings.proxy.enabled {
        let cfg = app.config.clone();
        app.configure(cfg, true).await;
    }
    loop {
        tokio::select! {
            request = requests.recv() => {
                let Some(request) = request else { break };
                match request {
                    Request::Shutdown => break,
                    Request::OpenLink(link) => {
                        let launched = tokio::task::spawn_blocking(move || launch_link(&link))
                            .await
                            .unwrap_or(false);
                        if !launched {
                            app.status("无法打开该链接").await;
                        }
                    }
                    Request::SelectAccount(id) => {
                        app.plugins.invalidate_send();
                        app.plugins.bind_host_chat(None);
                        if app.select(id).await.is_err() {
                            app.status("无法打开该账号的数据目录").await;
                        }
                    }
                    Request::UsePhoneLogin(id) => {
                        app.use_phone_login(id).await;
                    }
                    Request::SaveConfig(cfg) => app.configure(*cfg, false).await,
                    Request::Plugin(request) => {
                        plugins::handle_request(&app.root, &mut app.config, &app.plugins, request).await;
                    }
                    Request::MediaSync(sync) => {
                        media.command(ServiceCommand::Sync(sync)).await;
                    }
                    Request::MediaControl(control) => {
                        media.command(ServiceCommand::Control(control)).await;
                    }
                    Request::MediaSave(save) => {
                        media.command(ServiceCommand::Save(save)).await;
                    }
                    Request::DownloadMedia(..) => {}
                    request => {
                        if let Request::Authorize(id, Login::Qr) = &request {
                            app.prefer_phone.remove(id);
                        }
                        if matches!(&request, Request::Open(..) | Request::CloseChat(..)) {
                            app.plugins.invalidate_send();
                        }
                        match &request {
                            Request::Open(id, chat) if *app.active.borrow() == *id => app.plugins.bind_host_chat(Some((*id, *chat))),
                            Request::CloseChat(id, chat) => app.plugins.close_host_chat(*id, *chat),
                            _ => {}
                        }
                        if let Request::Send(account, send) = &request
                            && !app.plugins.consume_send(*account, send)
                            && app.plugins.requires_prepared()
                        {
                            app.plugins.notice("请先完成插件发送前检查").await;
                            continue;
                        }
                        let Some(id) = account_id(&request) else {
                            continue;
                        };
                        let creates_chat = matches!(
                            request,
                            Request::CreateGroup(..) | Request::CreateChannel(..)
                        );
                        let closed = app
                            .accounts
                            .get(&id)
                            .is_none_or(|slot| slot.inbox.try_send(request).is_err());
                        if closed {
                            if creates_chat {
                                let _ = app.out.send(Update::CreateFailed(id)).await;
                            } else {
                                app.status("会话队列繁忙，请重试").await;
                            }
                        }
                    }
                }
            }
            Some(job) = host_chat.recv() => {
                let account = job.context.account;
                if !job.context.is_current() || *app.active.borrow() != account
                    || app.config.settings.privacy.streamer_mode
                {
                    let _ = job.reply.send(Err(exd_plugins::HostFailure::StaleContext));
                } else if let Some(slot) = app.accounts.get(&account) {
                    if let Err(error) = slot.inbox.try_send(Request::HostChat(job))
                        && let Request::HostChat(job) = error.into_inner()
                    {
                        let _ = job.reply.send(Err(exd_plugins::HostFailure::Failed));
                    }
                } else {
                    let _ = job.reply.send(Err(exd_plugins::HostFailure::StaleContext));
                }
            }
            download = downloads.recv() => {
                if let Some((account, file_id)) = download
                    && let Some(slot) = app.accounts.get(&account)
                {
                    let _ = slot.inbox.try_send(Request::DownloadMedia(account, file_id));
                }
            }
            Some(keys) = keys_rx.recv() => {
                app.persist_credentials(keys).await;
            }
        }
    }
    let slots = std::mem::take(&mut app.accounts);
    let joins = slots
        .into_values()
        .map(|slot| {
            let _ = slot.close.send(());
            slot.joined
        })
        .collect::<Vec<_>>();
    for task in joins {
        let _ = task.await;
    }
    if let Some(proxy) = app.proxy {
        proxy.close().await?;
    }
    app.media.command(ServiceCommand::Shutdown).await;
    let _ = media_joined.await;
    app.plugins.close().await;
    let _ = app.out.send(Update::Stopped).await;
    Ok(())
}

impl Runtime {
    async fn select(&mut self, id: i64) -> Result {
        if self
            .accounts
            .get(&id)
            .is_some_and(|slot| slot.joined.is_finished())
        {
            self.accounts.remove(&id);
        }
        if self.accounts.contains_key(&id) {
            self.out
                .send(Update::Accounts(self.store.accounts().await?, id))
                .await?;
            self.active.send_replace(id);
            return Ok(());
        }
        let session = TdSession::open_account(&self.root, id).await?;
        let path = session.tdlib_dir().ok_or("missing new account path")?;
        let accounts = self.store.accounts().await?;
        let name = accounts
            .iter()
            .find(|a| a.id == id)
            .map(|a| a.label.clone())
            .unwrap_or_else(|| format!("账号 {id}"));
        let account = self
            .store
            .account(id, name, path.to_string_lossy().into_owned())
            .await?;
        self.out
            .send(Update::Accounts(self.store.accounts().await?, id))
            .await?;
        self.active.send_replace(id);
        let (inbox, rx) = mpsc::channel(32);
        let (close, shutdown) = oneshot::channel();
        let actor = account::Actor::new(
            id,
            account,
            path.to_owned(),
            self.out.clone(),
            self.active.subscribe(),
            self.preferences.subscribe(),
            self.media.clone(),
            self.keys_tx.clone(),
            self.prefer_phone.contains(&id),
        );
        let joined = tokio::spawn(async move {
            actor.run(session, rx, shutdown).await;
        });
        self.accounts.insert(
            id,
            Slot {
                inbox,
                close,
                joined,
            },
        );
        Ok(())
    }

    async fn configure(&mut self, mut config: AppConfig, start: bool) {
        config.credentials = self.config.credentials.clone();
        config
            .settings
            .plugins
            .clone_from(&self.config.settings.plugins);
        let streamer_changed =
            config.settings.privacy.streamer_mode != self.config.settings.privacy.streamer_mode;
        if start || config.settings.proxy != self.config.settings.proxy {
            if let Some(proxy) = self.proxy.take()
                && proxy.close().await.is_err()
            {
                self.status("代理停止失败").await;
            }
            if config.settings.proxy.enabled {
                match LocalProxy::start(&mut config).await {
                    Ok(proxy) => self.proxy = Some(proxy),
                    Err(error) => {
                        tracing::warn!("proxy bind failed: {error}");
                        self.status("代理启动失败，请检查监听端口和域名").await;
                    }
                }
            }
        }
        let proxy = self.proxy.as_ref().map(|p| p.endpoint.clone());
        let credentials = crate::login::resolve_credentials(&config.credentials);
        let prefs = Preferences {
            privacy: config.settings.privacy.clone(),
            proxy: proxy.clone(),
            save_folder: config.save_folder.clone(),
            credentials,
        };
        self.preferences.send_if_modified(|previous| {
            if *previous == prefs {
                false
            } else {
                *previous = prefs;
                true
            }
        });
        let _ = self
            .out
            .send(Update::Proxy(
                proxy.map(|p| format!("{}:{}", p.server, p.port)),
            ))
            .await;
        self.config = config;
        if streamer_changed {
            self.plugins
                .configure(
                    self.config.settings.plugins.clone(),
                    self.config.settings.privacy.streamer_mode,
                )
                .await;
        }
        let snapshot = self.config.clone();
        let root = self.root.clone();
        if matches!(
            tokio::task::spawn_blocking(move || snapshot.save(&root)).await,
            Ok(Ok(()))
        ) {
            let _ = self.out.send(Update::Saved).await;
        } else {
            self.status("设置未写入磁盘").await;
        }
    }

    async fn persist_credentials(&mut self, keys: ApiCredentials) {
        let changed = self.config.credentials.telegram_api_id != Some(keys.id())
            || self.config.credentials.telegram_api_hash.as_deref() != Some(keys.hash());
        self.preferences.send_modify(|prefs| {
            prefs.credentials = Some(keys.clone());
        });
        if !changed {
            return;
        }
        self.config.credentials.telegram_api_id = Some(keys.id());
        self.config.credentials.telegram_api_hash = Some(keys.hash().to_owned());
        let snapshot = self.config.clone();
        let root = self.root.clone();
        if !matches!(
            tokio::task::spawn_blocking(move || snapshot.save(&root)).await,
            Ok(Ok(()))
        ) {
            self.status("应用凭据已启用，但未能写入本机配置").await;
        }
    }

    async fn use_phone_login(&mut self, id: i64) {
        self.prefer_phone.insert(id);
        if let Some(mut slot) = self.accounts.remove(&id) {
            let _ = slot.inbox.try_send(Request::UsePhoneLogin(id));
            if tokio::time::timeout(Duration::from_secs(4), &mut slot.joined)
                .await
                .is_err()
            {
                let _ = slot.close.send(());
                let _ = slot.joined.await;
            }
        }
        if self.select(id).await.is_err() {
            self.status("无法切换到手机号登录").await;
        }
    }

    async fn status(&self, message: &str) {
        let _ = self.out.send(Update::Status(message.into())).await;
    }
}

fn account_id(req: &Request) -> Option<i64> {
    match *req {
        Request::Credentials(id, _)
        | Request::Authorize(id, _)
        | Request::LoadChats(id, _)
        | Request::Open(id, _)
        | Request::CloseChat(id, _)
        | Request::SavedMessages(id)
        | Request::Contacts(id, ..)
        | Request::OpenContact(id, _)
        | Request::CreateGroup(id, ..)
        | Request::CreateChannel(id, _)
        | Request::Earlier(id, ..)
        | Request::Send(id, _)
        | Request::Typing(id, _)
        | Request::Read(id, ..)
        | Request::CheckPaste(id, ..)
        | Request::Edits(id, ..)
        | Request::Purge(id, ..)
        | Request::PurgeAll(id)
        | Request::SetTopicHidden(id, ..)
        | Request::SetRadar(id, _)
        | Request::DownloadMedia(id, _)
        | Request::Forward { account: id, .. } => Some(id),
        _ => None,
    }
}

fn save_radar(path: &Path, rules: &[exd_privacy::RadarRule]) -> Result {
    use std::io::Write as _;
    let mut tmp = tempfile::NamedTempFile::new_in(path)?;
    serde_json::to_writer(tmp.as_file_mut(), rules)?;
    tmp.flush()?;
    tmp.as_file().sync_all()?;
    tmp.persist(path.join("radar.json"))?;
    Ok(())
}

fn launch_link(link: &str) -> bool {
    let Ok(url) = url::Url::parse(link).or_else(|err| {
        if err == url::ParseError::RelativeUrlWithoutBase {
            url::Url::parse(&format!("https://{link}"))
        } else {
            Err(err)
        }
    }) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    let opener = if cfg!(target_os = "macos") {
        "/usr/bin/open"
    } else if cfg!(windows) {
        "explorer.exe"
    } else {
        "xdg-open"
    };
    std::process::Command::new(opener)
        .arg(url.as_str())
        .status()
        .is_ok_and(|status| status.success())
}
