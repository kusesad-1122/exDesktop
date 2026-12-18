//! One account's privacy state, commands and event consumption.
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use exd_plugins::{ChatMutation, HostFailure};
use exd_privacy::{PrivacyLayer, Radar};
use exd_proto::{
    ApiCredentials, AuthState, Chat, ChatAction, ChatIndex, ChatList, ClientError, Command, Event,
    ForumOffset, ForumQuery, ForumTopic, Forward, HistoryQuery, Message, Profile, ReadMode, Reply,
    TdRequests, TdSession,
};
use exd_store::Account;
use exd_ui::bridge::{Details, HistoryPage, HostChatRequest, Login, Request, Update};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::{JoinHandle, JoinSet},
};

use super::Preferences;
use crate::media::MediaHandle;

const CALL: Duration = Duration::from_secs(12);
const HISTORY: u8 = 50;

enum Bringing {
    Idle,
    WaitingForKeys,
    Parameters,
}

#[derive(Clone, Copy)]
enum Job {
    Quiet,
    Auth,
    Init,
    Chats(ChatList),
    ChatIds,
    Profile,
    OpenResolved,
    Created,
    History { chat: i64, before: i64 },
    Topics(i64),
    Sent(i64),
    Auto,
}

struct Timeline {
    chat: i64,
    messages: BTreeMap<i64, Message>,
    topics: Vec<ForumTopic>,
}
impl Timeline {
    fn new(chat: i64) -> Self {
        Self {
            chat,
            messages: BTreeMap::new(),
            topics: Vec::new(),
        }
    }
}

pub(super) struct Actor {
    id: i64,
    dir: PathBuf,
    store: Account,
    privacy: PrivacyLayer,
    index: ChatIndex,
    chats: HashMap<i64, Chat>,
    auth: AuthState,
    profile: Option<Arc<Profile>>,
    bring: Bringing,
    timeline: Option<Timeline>,
    out: mpsc::Sender<Update>,
    active: watch::Receiver<i64>,
    preferences: watch::Receiver<Preferences>,
    jobs: JoinSet<(Job, Result<Reply, ClientError>)>,
    contacts: Option<JoinHandle<()>>,
    media: MediaHandle,
    keys_tx: mpsc::Sender<ApiCredentials>,
    pending_keys: Option<ApiCredentials>,
    prefer_phone: bool,
    qr_requested: bool,
    resetting_auth: bool,
}

impl Actor {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        id: i64,
        store: Account,
        dir: PathBuf,
        out: mpsc::Sender<Update>,
        active: watch::Receiver<i64>,
        preferences: watch::Receiver<Preferences>,
        media: MediaHandle,
        keys_tx: mpsc::Sender<ApiCredentials>,
        prefer_phone: bool,
    ) -> Self {
        let privacy = {
            let prefs = preferences.borrow();
            let mut privacy = PrivacyLayer::new(prefs.privacy.clone(), store.clone(), dir.clone());
            privacy.set_media_folder(prefs.media_folder(id));
            privacy
        };
        Self {
            id,
            dir,
            store,
            privacy,
            index: ChatIndex::default(),
            chats: HashMap::new(),
            auth: AuthState::WaitTdlibParameters,
            profile: None,
            bring: Bringing::Idle,
            timeline: None,
            out,
            active,
            preferences,
            jobs: JoinSet::new(),
            contacts: None,
            media,
            keys_tx,
            pending_keys: None,
            prefer_phone,
            qr_requested: false,
            resetting_auth: false,
        }
    }

    pub(super) async fn run(
        mut self,
        mut session: TdSession,
        mut inbox: mpsc::Receiver<Request>,
        mut shutdown: oneshot::Receiver<()>,
    ) {
        let requests = session.requests();
        let initial_prefs = self.preferences.borrow_and_update().clone();
        let mut current_proxy = initial_prefs.proxy;
        let (tx, mut events) = mpsc::channel(512);
        let (stop, mut stop_rx) = oneshot::channel();
        let actor_id = self.id;
        let pump = tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    _=&mut stop_rx=>break,
                    event=session.receive()=>match event {
                        Ok(Some(event))=>{
                            if tx.try_send(event).is_err(){
                                tracing::error!(account=actor_id,"account event consumer overflowed; closing for consistency");
                                break;
                            }
                        }
                        Ok(None)=>break,
                        Err(e)=>tracing::warn!(account=actor_id,"TDLib update decode: {e}"),
                    }
                }
            }
            if let Err(e) = session.close().await {
                tracing::error!(account = actor_id, "TDLib close: {e}");
            }
        });

        let path = self.dir.join("radar.json");
        if let Ok(Ok(bytes)) = tokio::task::spawn_blocking(move || std::fs::read(path)).await
            && let Ok(rules) = serde_json::from_slice(&bytes)
            && let Ok(radar) = Radar::compile(rules)
        {
            self.privacy.set_radar(radar);
        }
        self.call(&requests, Job::Quiet, Command::GetAuthorizationState);
        loop {
            tokio::select! {
                biased;
                _=&mut shutdown=>break,
                update=events.recv()=>{
                    if let Some(event)=update {self.event(&requests,event,current_proxy.as_ref()).await;}
                    else {
                        if !self.resetting_auth {
                            self.publish(Update::Authorization(self.id, AuthState::Closed)).await;
                            self.publish(Update::Status("原生会话已关闭，可重新连接。".into())).await;
                        }
                        break;
                    }
                },
                changed=self.active.changed()=>{
                    if changed.is_err(){break;}
                    if self.is_active(){self.hydrate().await;}
                }
                changed=self.preferences.changed()=>{
                    if changed.is_err(){break;}
                    let prefs=self.preferences.borrow_and_update().clone();
                    self.privacy.set_media_folder(prefs.media_folder(self.id));
                    self.privacy.configure(prefs.privacy);
                    if matches!(self.auth, AuthState::WaitTdlibParameters)
                        && matches!(self.bring, Bringing::WaitingForKeys)
                        && let Some(keys)=prefs.credentials
                    {
                        self.initialize(&requests,keys);
                    }
                    if prefs.proxy!=current_proxy {
                        current_proxy=prefs.proxy;
                        if !matches!(self.auth, AuthState::WaitTdlibParameters | AuthState::Closing | AuthState::Closed) {
                            self.proxy(&requests,current_proxy.as_ref());
                        }
                    }
                    if let Some(chat)=self.timeline.as_ref().map(|t|t.chat) {
                        self.post_timeline(chat,false,false).await;
                    }
                }
                result=self.jobs.join_next(),if !self.jobs.is_empty()=>{
                    if let Some(Ok((job,result)))=result {self.reply(&requests,job,result).await;}
                }
                req=inbox.recv()=>{
                    if let Some(req)=req {self.request(&requests,req).await;}else{break;}
                }
            }
        }
        if let Some(contacts) = self.contacts.take() {
            contacts.abort();
            let _ = contacts.await;
        }
        self.jobs.shutdown().await;
        let _ = stop.send(());
        let _ = pump.await;
    }

    fn is_active(&self) -> bool {
        *self.active.borrow() == self.id
    }

    async fn publish(&self, update: Update) {
        if self.is_active() {
            let _ = self.out.send(update).await;
        }
    }

    async fn hydrate(&self) {
        self.publish(Update::Authorization(self.id, self.auth.clone()))
            .await;
        if matches!(self.bring, Bringing::WaitingForKeys) {
            self.publish(Update::NeedsCredentials(self.id)).await;
        }
        if let Some(profile) = &self.profile {
            self.publish(Update::Profile(self.id, profile.clone()))
                .await;
        }
        self.publish(Update::Chats(
            self.id,
            Arc::new(self.chats.values().cloned().collect()),
        ))
        .await;
        let (folders, main) = self.index.folders();
        if !folders.is_empty() {
            self.publish(Update::Native(
                self.id,
                Arc::new(Event::ChatFolders {
                    chat_folders: folders.to_vec(),
                    main_chat_list_position: main,
                }),
            ))
            .await;
        }
    }

    fn call(&mut self, requests: &TdRequests, job: Job, command: Command) {
        if let Some(command) = self.privacy.outbound(command) {
            if self.jobs.len() >= 96 {
                let update = if matches!(job, Job::Created) {
                    Update::CreateFailed(self.id)
                } else {
                    Update::Status("账号请求队列已满".into())
                };
                let _ = self.out.try_send(update);
                return;
            }
            let requests = requests.clone();
            self.jobs
                .spawn(async move { (job, requests.call(command, CALL).await) });
        }
    }

    fn initialize(&mut self, requests: &TdRequests, keys: ApiCredentials) {
        self.pending_keys = Some(keys.clone());
        self.bring = Bringing::Parameters;
        let requests = requests.clone();
        self.jobs.spawn(async move {
            (
                Job::Init,
                requests.initialize(keys, CALL).await.map(|()| Reply::Ok),
            )
        });
    }
    fn proxy(&mut self, requests: &TdRequests, endpoint: Option<&exd_proto::MtprotoProxy>) {
        if let Some(proxy) = endpoint {
            self.call(requests, Job::Auth, Command::AddProxy(proxy.clone(), true));
        } else {
            self.call(requests, Job::Quiet, Command::DisableProxy);
        }
    }

    async fn event(
        &mut self,
        requests: &TdRequests,
        event: Event,
        proxy: Option<&exd_proto::MtprotoProxy>,
    ) {
        if let Event::File { file } = &event {
            self.media.file(self.id, file.clone());
        }
        if let Event::Authorization {
            authorization_state,
        } = event
        {
            self.auth = authorization_state;
            self.publish(Update::Authorization(self.id, self.auth.clone()))
                .await;
            match self.auth {
                AuthState::WaitTdlibParameters if matches!(self.bring, Bringing::Idle) => {
                    let keys = self.preferences.borrow().credentials.clone();
                    if let Some(keys) = keys {
                        self.initialize(requests, keys);
                    } else {
                        self.bring = Bringing::WaitingForKeys;
                        self.publish(Update::NeedsCredentials(self.id)).await;
                    }
                }
                AuthState::WaitPhoneNumber => {
                    self.proxy(requests, proxy);
                    if !self.prefer_phone && !self.qr_requested {
                        self.qr_requested = true;
                        self.call(requests, Job::Auth, Command::RequestQrCode);
                    }
                }
                _ => {}
            }
            if self.auth == AuthState::Ready {
                self.call(requests, Job::Profile, Command::GetMe);
                self.call(
                    requests,
                    Job::Chats(ChatList::Main),
                    Command::LoadChats(ChatList::Main, 50),
                );
            }
            return;
        }
        if matches!(event, Event::MessageSendSucceeded { .. }) && {
            let prefs = self.preferences.borrow();
            prefs.privacy.ayu_features && prefs.privacy.ghost_enabled && prefs.privacy.ghost_offline
        } {
            self.call(requests, Job::Auto, Command::SetOnline(false));
        }
        match self.privacy.inbound(event, now()).await {
            Ok(inbound) => {
                for command in inbound.commands {
                    if !matches!(command, Command::SetOnline(false)) {
                        self.call(requests, Job::Auto, command);
                    }
                }
                let radar_chat = inbound.radar.first().map(|hit| hit.chat_id);
                if let Some(chat) = radar_chat {
                    self.details(chat).await;
                }
                for saved in inbound.saved_media {
                    self.publish(Update::SavedMedia(saved.path)).await;
                }
                if let Some(event) = inbound.event {
                    self.apply_event(event).await;
                }
            }
            Err(e) => tracing::warn!(account = self.id, "privacy update: {e}"),
        }
    }

    async fn apply_event(&mut self, event: Event) {
        let mut changed = None;
        let mut rebuild = false;
        if let Some(timeline) = &mut self.timeline {
            match &event {
                Event::NewMessage { message }
                | Event::MessageSendSucceeded { message, .. }
                | Event::MessageSendFailed { message, .. }
                    if message.chat_id == timeline.chat =>
                {
                    if let Event::MessageSendSucceeded { old_message_id, .. } = event {
                        timeline.messages.remove(&old_message_id);
                        rebuild = true;
                    }
                    timeline.messages.insert(message.id, message.clone());
                    changed = Some(message.id);
                }
                Event::MessageContent {
                    chat_id,
                    message_id,
                    new_content,
                } if *chat_id == timeline.chat => {
                    if let Some(message) = timeline.messages.get_mut(message_id) {
                        message.content = new_content.clone();
                        changed = Some(*message_id);
                    }
                }
                Event::MessageEdited {
                    chat_id,
                    message_id,
                    edit_date,
                } if *chat_id == timeline.chat => {
                    if let Some(message) = timeline.messages.get_mut(message_id) {
                        message.edit_date = *edit_date;
                        changed = Some(*message_id);
                    }
                }
                Event::DeleteMessages {
                    chat_id,
                    message_ids,
                    is_permanent: true,
                    from_cache: false,
                } if *chat_id == timeline.chat => {
                    for id in message_ids {
                        timeline.messages.remove(id);
                    }
                    rebuild = true;
                }
                _ => {}
            }
        }
        self.index.apply(&event);
        match &event {
            Event::NewChat { chat } => {
                self.chats.insert(chat.id, chat.clone());
            }
            Event::ChatPosition { chat_id, .. }
            | Event::ChatLastMessage { chat_id, .. }
            | Event::ChatReadInbox { chat_id, .. }
            | Event::ChatUnreadMentions { chat_id, .. } => {
                if let Some(chat) = self.index.chat(*chat_id) {
                    self.chats.insert(*chat_id, chat.clone());
                }
            }
            _ => {}
        }
        self.publish(Update::Native(self.id, Arc::new(event))).await;
        if let Some(chat) = self.timeline.as_ref().map(|t| t.chat) {
            if rebuild {
                self.post_timeline(chat, false, false).await;
            } else if let Some(id) = changed {
                self.post_patch(chat, id).await;
            }
        }
    }

    fn plugin_chat(&mut self, native: &TdRequests, call: HostChatRequest) {
        let HostChatRequest {
            context,
            mutation,
            reply,
        } = call;
        let chat = context.chat;
        let Some(timeline) = self
            .timeline
            .as_ref()
            .filter(|timeline| timeline.chat == chat)
        else {
            let _ = reply.send(Err(HostFailure::StaleContext));
            return;
        };
        if context.account != self.id
            || !context.is_current()
            || !matches!(self.auth, AuthState::Ready)
            || self.jobs.len() >= 96
        {
            let _ = reply.send(Err(HostFailure::StaleContext));
            return;
        }
        let selected = match &mutation {
            ChatMutation::Send(text) => {
                if text.chat_id != chat || text.topic != context.topic {
                    let _ = reply.send(Err(HostFailure::StaleContext));
                    return;
                }
                None
            }
            ChatMutation::Edit { message, .. } | ChatMutation::Delete(message) => Some(*message),
        };
        if selected.is_some_and(|message| {
            context.message != Some(message)
                || !timeline
                    .messages
                    .get(&message)
                    .is_some_and(|message| message.is_outgoing && message.sending_state.is_none())
        }) {
            let _ = reply.send(Err(HostFailure::StaleContext));
            return;
        }
        let job = if matches!(&mutation, ChatMutation::Send(_)) {
            Job::Sent(chat)
        } else {
            Job::Quiet
        };
        let wants_message = !matches!(&mutation, ChatMutation::Delete(_));
        let Some(command) = self
            .privacy
            .outbound(crate::plugin_host::command(&context, mutation))
        else {
            let _ = reply.send(Err(HostFailure::StaleContext));
            return;
        };
        let native = native.clone();
        self.jobs.spawn(async move {
            if !context.is_current() || reply.is_closed() {
                let _ = reply.send(Err(HostFailure::StaleContext));
                return (Job::Quiet, Ok(Reply::Ok));
            }
            let response = native.call(command, Duration::from_secs(8)).await;
            let accepted = if wants_message {
                matches!(&response, Ok(Reply::Message(message)) if message.chat_id == chat)
            } else {
                matches!(&response, Ok(Reply::Ok))
            };
            let _ = reply.send(if accepted {
                Ok(None)
            } else {
                Err(HostFailure::Failed)
            });
            if accepted {
                (job, response)
            } else {
                (Job::Quiet, Ok(Reply::Ok))
            }
        });
    }

    async fn request(&mut self, native: &TdRequests, request: Request) {
        match request {
            Request::Credentials(_, keys)
                if matches!(self.auth, AuthState::WaitTdlibParameters)
                    && !matches!(self.bring, Bringing::Parameters) =>
            {
                self.initialize(native, keys)
            }
            Request::UsePhoneLogin(_)
                if matches!(self.auth, AuthState::WaitOtherDeviceConfirmation { .. }) =>
            {
                self.resetting_auth = true;
                self.call(native, Job::Quiet, Command::LogOut);
            }
            Request::Authorize(_, login) => {
                if matches!(login, Login::Qr) {
                    self.prefer_phone = false;
                    self.qr_requested = true;
                }
                self.call(
                    native,
                    Job::Auth,
                    match login {
                        Login::Phone(number) => Command::SetPhoneNumber(number),
                        Login::Qr => Command::RequestQrCode,
                        Login::Code(code) => Command::CheckCode(code),
                        Login::Email(email) => Command::SetEmailAddress(email),
                        Login::EmailCode(code) => Command::CheckEmailCode(code),
                        Login::Password(password) => Command::CheckPassword(password),
                    },
                )
            }
            Request::LoadChats(_, list) => {
                self.call(native, Job::Chats(list), Command::LoadChats(list, 50))
            }
            Request::Open(_, chat) => {
                if let Some(previous) = self.timeline.take() {
                    self.call(native, Job::Quiet, Command::CloseChat(previous.chat));
                }
                self.timeline = Some(Timeline::new(chat));
                self.call(native, Job::Quiet, Command::OpenChat(chat));
                self.history(native, chat, 0);
                self.details(chat).await;
                if self
                    .chats
                    .get(&chat)
                    .is_some_and(|chat| chat.view_as_topics)
                {
                    self.call(
                        native,
                        Job::Topics(chat),
                        Command::GetForumTopics(ForumQuery {
                            chat_id: chat,
                            query: String::new(),
                            cursor: ForumOffset::default(),
                            limit: 50,
                        }),
                    );
                }
            }
            Request::CloseChat(_, chat) => {
                if self.timeline.as_ref().is_some_and(|t| t.chat == chat) {
                    self.timeline = None;
                    self.call(native, Job::Quiet, Command::CloseChat(chat));
                }
            }
            Request::SavedMessages(_) => {
                if let Some(profile) = &self.profile {
                    self.call(
                        native,
                        Job::OpenResolved,
                        Command::CreatePrivateChat(profile.id),
                    );
                }
            }
            Request::Contacts(_, serial, query) => {
                if let Some(old) = self.contacts.take() {
                    old.abort();
                }
                self.contacts = Some(tokio::spawn(contact_search(
                    native.clone(),
                    self.out.clone(),
                    self.id,
                    serial,
                    query,
                )));
            }
            Request::OpenContact(_, user) => {
                self.call(native, Job::OpenResolved, Command::CreatePrivateChat(user));
            }
            Request::CreateGroup(_, title, users) => {
                self.call(native, Job::Created, Command::CreateGroup { title, users });
            }
            Request::CreateChannel(_, title) => {
                self.call(native, Job::Created, Command::CreateChannel(title));
            }
            Request::Earlier(_, chat, before) => self.history(native, chat, before),
            Request::Send(_, send) => {
                self.call(native, Job::Sent(send.chat_id), Command::SendText(send))
            }
            Request::HostChat(request) => self.plugin_chat(native, request),
            Request::Forward { from, id, to, .. } => self.call(
                native,
                Job::Auth,
                Command::ForwardMessages(Forward {
                    chat_id: to,
                    topic: None,
                    from_chat_id: from,
                    message_ids: vec![id],
                    send_copy: false,
                    remove_caption: false,
                }),
            ),
            Request::Typing(_, chat) => self.call(
                native,
                Job::Quiet,
                Command::SendChatAction {
                    chat_id: chat,
                    topic: None,
                    action: ChatAction::Typing,
                },
            ),
            Request::Read(_, chat, id, force) => self.call(
                native,
                Job::Quiet,
                Command::ViewMessages {
                    chat_id: chat,
                    message_ids: vec![id],
                    mode: if force {
                        ReadMode::ForceRead
                    } else {
                        ReadMode::Normal
                    },
                },
            ),
            Request::DownloadMedia(_, file_id) => self.call(
                native,
                Job::Auto,
                Command::DownloadFile(exd_proto::Download::whole(file_id)),
            ),
            Request::CheckPaste(_, serial, text) => {
                self.publish(Update::Paste(
                    self.id,
                    serial,
                    self.privacy.paste_warning(&text),
                ))
                .await
            }
            Request::Edits(_, chat, msg) => match self.store.edits(chat, msg).await {
                Ok(rows) => {
                    self.publish(Update::Edits(self.id, chat, msg, Arc::new(rows)))
                        .await
                }
                Err(_) => {
                    self.publish(Update::Status("无法打开编辑历史".into()))
                        .await
                }
            },
            Request::Purge(_, chat, msg) => match self.privacy.purge_deleted(chat, msg).await {
                Ok(_) => self.publish(Update::Purged(self.id, chat, msg)).await,
                Err(_) => self.publish(Update::Status("清理未完成".into())).await,
            },
            Request::PurgeAll(_) => match self.store.purge_all_deleted().await {
                Ok(_) => self.publish(Update::PurgedAll(self.id)).await,
                Err(_) => self.publish(Update::Status("清理未完成".into())).await,
            },
            Request::SetTopicHidden(_, chat, topic, hidden) => {
                let result = if hidden {
                    self.store.hide_topic(chat, topic).await
                } else {
                    self.store.show_topic(chat, topic).await
                };
                if result.is_ok() {
                    self.details(chat).await;
                }
            }
            Request::SetRadar(_, rules) => {
                if let Ok(radar) = Radar::compile(rules.clone()) {
                    let dir = self.dir.clone();
                    let persisted = tokio::task::spawn_blocking(move || {
                        super::save_radar(&dir, &rules).is_ok()
                    })
                    .await
                    .unwrap_or(false);
                    if persisted {
                        self.privacy.set_radar(radar);
                        self.publish(Update::Status("账号雷达规则已保存".into()))
                            .await;
                    } else {
                        self.publish(Update::Status("无法保存雷达规则".into()))
                            .await;
                    }
                } else {
                    self.publish(Update::Status("关键词或正则表达式无效".into()))
                        .await;
                }
            }
            _ => {}
        }
    }

    async fn reply(&mut self, native: &TdRequests, job: Job, result: Result<Reply, ClientError>) {
        let response = match result {
            Ok(response) => response,
            Err(error) => {
                if matches!(job, Job::Created) {
                    self.publish(Update::CreateFailed(self.id)).await;
                    return;
                }
                if matches!(job, Job::Init) {
                    self.pending_keys = None;
                    self.bring = Bringing::WaitingForKeys;
                    self.publish(Update::NeedsCredentials(self.id)).await;
                }
                if let Job::Chats(list) = job
                    && matches!(error, ClientError::Td { code: 404, .. })
                {
                    self.call(native, Job::ChatIds, Command::GetChats(list, 100));
                } else if !matches!(job, Job::Quiet | Job::Auto | Job::Topics(_)) {
                    let code = match error {
                        ClientError::Td { code, .. } => code,
                        _ => 0,
                    };
                    self.publish(Update::Status(format!("Telegram 请求未完成（{code}）")))
                        .await;
                }
                return;
            }
        };
        match (job, response) {
            (Job::Init, Reply::Ok) => {
                if let Some(keys) = self.pending_keys.take() {
                    let _ = self.keys_tx.try_send(keys);
                }
            }
            (Job::Chats(list), Reply::Ok) => {
                self.call(native, Job::ChatIds, Command::GetChats(list, 100))
            }
            (Job::ChatIds, Reply::Chats(_)) => self.hydrate().await,
            (Job::Profile, Reply::Profile(profile)) => {
                let profile = Arc::new(profile);
                self.profile = Some(profile.clone());
                self.publish(Update::Profile(self.id, profile)).await;
            }
            (
                Job::Created,
                Reply::CreatedGroup {
                    chat_id,
                    failed_invitations,
                },
            ) => {
                if failed_invitations != 0 {
                    self.publish(Update::Status(format!(
                        "有 {failed_invitations} 位联系人未能加入群组"
                    )))
                    .await;
                }
                self.call(native, Job::OpenResolved, Command::GetChat(chat_id));
            }
            (Job::OpenResolved | Job::Created, Reply::Chat(chat)) => {
                self.index.insert(chat.clone());
                self.chats.insert(chat.id, chat.clone());
                self.publish(Update::OpenChat(self.id, Arc::new(chat)))
                    .await;
            }
            (Job::Topics(chat), Reply::ForumTopics(ts)) => {
                if let Some(t) = self.timeline.as_mut().filter(|t| t.chat == chat) {
                    t.topics = ts.topics;
                    self.details(chat).await;
                }
            }
            (Job::History { chat, before }, Reply::Messages(mut messages)) => {
                if self.timeline.as_ref().is_none_or(|t| t.chat != chat) {
                    return;
                }
                if before > 0 {
                    messages.retain(|m| m.id < before);
                }
                let end = messages.is_empty();
                let oldest = messages.iter().map(|m| m.id).min();
                let newest = if before == 0 { None } else { Some(before - 1) };
                if self.privacy.ingest_history(&messages).await.is_err() {
                    self.publish(Update::Status("会话历史未能写入本地归档".into()))
                        .await;
                    return;
                }
                let mut rows = messages.clone();
                rows.sort_by_key(|m| (m.date, m.id));
                let folds = self.privacy.fold_history(chat, &rows);
                if let Some(t) = &mut self.timeline {
                    t.messages
                        .extend(messages.iter().cloned().map(|m| (m.id, m)));
                }
                match self
                    .privacy
                    .merge_page(chat, messages, oldest, newest, 200)
                    .await
                {
                    Ok(rows) => {
                        self.publish(Update::History(Arc::new(HistoryPage {
                            account: self.id,
                            chat,
                            rows,
                            folds,
                            append: before > 0,
                            end_reached: end,
                        })))
                        .await
                    }
                    Err(_) => {
                        self.publish(Update::Status("无法读取已保存消息".into()))
                            .await
                    }
                }
            }
            (Job::Sent(chat), Reply::Message(message)) => {
                if let Some(t) = self.timeline.as_mut().filter(|t| t.chat == chat)
                    && !t
                        .messages
                        .values()
                        .any(|m| m.id == message.id && m.sending_state.is_none())
                {
                    let id = message.id;
                    t.messages.insert(id, message);
                    self.post_patch(chat, id).await;
                }
            }
            (Job::Auto, Reply::File(file)) => {
                if let Ok(inbound) = self.privacy.inbound(Event::File { file }, now()).await {
                    for saved in inbound.saved_media {
                        self.publish(Update::SavedMedia(saved.path)).await;
                    }
                }
            }
            _ => {}
        }
    }

    fn history(&mut self, native: &TdRequests, chat: i64, before: i64) {
        self.call(
            native,
            Job::History { chat, before },
            Command::GetChatHistory(HistoryQuery {
                chat_id: chat,
                from_message_id: before,
                offset: 0,
                limit: HISTORY,
                only_local: false,
            }),
        );
    }

    async fn post_patch(&self, chat: i64, id: i64) {
        let Some(message) = self
            .timeline
            .as_ref()
            .and_then(|t| t.messages.get(&id))
            .cloned()
        else {
            return;
        };
        if let Ok(rows) = self
            .privacy
            .merge_page(chat, vec![message], Some(id), Some(id), 1)
            .await
        {
            self.publish(Update::History(Arc::new(HistoryPage {
                account: self.id,
                chat,
                rows,
                folds: Vec::new(),
                append: true,
                end_reached: false,
            })))
            .await;
        }
    }

    async fn post_timeline(&self, chat: i64, append: bool, end_reached: bool) {
        let Some(t) = self.timeline.as_ref().filter(|t| t.chat == chat) else {
            return;
        };
        let mut messages = t.messages.values().cloned().collect::<Vec<_>>();
        messages.sort_by_key(|m| (m.date, m.id));
        let oldest = messages.iter().map(|m| m.id).min();
        let folds = self.privacy.fold_history(chat, &messages);
        if let Ok(rows) = self
            .privacy
            .merge_page(chat, messages, oldest, None, 2048)
            .await
        {
            self.publish(Update::History(Arc::new(HistoryPage {
                account: self.id,
                chat,
                rows,
                folds,
                append,
                end_reached,
            })))
            .await;
        }
    }

    async fn details(&self, chat: i64) {
        if let Some(t) = self.timeline.as_ref().filter(|t| t.chat == chat)
            && let (Ok(hidden), Ok(radar)) =
                tokio::join!(self.store.hidden_topics(chat), self.store.hits(chat, 40))
        {
            self.publish(Update::Details(
                self.id,
                chat,
                Arc::new(Details {
                    topics: t.topics.clone(),
                    hidden,
                    radar,
                }),
            ))
            .await;
        }
    }
}

async fn contact_search(
    native: TdRequests,
    out: mpsc::Sender<Update>,
    account: i64,
    serial: u64,
    query: String,
) {
    let mut results = Vec::new();
    if let Ok(Reply::Users(ids)) = native.call(Command::SearchContacts(query), CALL).await {
        let mut requests = JoinSet::new();
        for user in ids.into_iter().take(60) {
            let native = native.clone();
            requests.spawn(async move { native.call(Command::GetUser(user), CALL).await });
        }
        while let Some(Ok(reply)) = requests.join_next().await {
            if let Ok(Reply::Profile(profile)) = reply {
                results.push(profile);
            }
        }
        results.sort_by(|a, b| {
            (&a.first_name, &a.last_name, a.id).cmp(&(&b.first_name, &b.last_name, b.id))
        });
    }
    let _ = out
        .send(Update::Contacts(account, serial, Arc::new(results)))
        .await;
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs() as i64)
}
