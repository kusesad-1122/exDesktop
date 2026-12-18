//! Dedicated plugin worker and the shared, user-initiated outgoing hook chain.
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use exd_core::{AppConfig, PluginSecurityLevel, PluginsConfig};
use exd_plugins::{
    BeforeSendAction, BeforeSendContext, CommandContext, CommandOutcome, EngineError, HostContext,
    InstallPreview, PluginEngine, ScopedPermission,
};
use exd_proto::SendText;
use exd_ui::bridge::{PluginGrant, PluginRequest, PluginUpdate, Update};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
};

const DECORATION_BUDGET: Duration = Duration::from_millis(100);
const MAX_DECORATIONS: usize = 64;
const PREPARED_LIFETIME: Duration = Duration::from_secs(30);

pub(crate) enum Prepared {
    Send(SendText),
    Notice(String),
}

pub(crate) async fn prepare_send(
    engine: &mut PluginEngine,
    mut send: SendText,
) -> Result<Prepared, EngineError> {
    if let Some(raw) = send.text.strip_prefix('/') {
        let (command, args) = raw.split_once(char::is_whitespace).unwrap_or((raw, ""));
        if !command.is_empty() {
            let context = CommandContext {
                chat_id: send.chat_id,
                command: command.to_owned(),
                args: args.trim_start().to_owned(),
                raw: send.text.clone(),
            };
            match engine.command(&context).await? {
                CommandOutcome::Unhandled => {}
                CommandOutcome::ReplaceText { text, .. } => send.text = text,
                CommandOutcome::Notice { message, .. } => return Ok(Prepared::Notice(message)),
            }
        }
    }
    let context = BeforeSendContext {
        chat_id: send.chat_id,
        text: send.text.clone(),
        reply_to: send.reply_to.as_ref().map(|reply| reply.message_id),
    };
    match engine.before_send(&context).await? {
        BeforeSendAction::Allow => {}
        BeforeSendAction::Modify { text, .. } => send.text = text,
        BeforeSendAction::Cancel { reason, .. } => return Ok(Prepared::Notice(reason)),
    }
    if send.text.trim().is_empty() {
        return Ok(Prepared::Notice("插件返回了空白消息".into()));
    }
    Ok(Prepared::Send(send))
}

pub(crate) fn preference_change(
    current: &PluginsConfig,
    request: &PluginRequest,
) -> Option<Result<PluginsConfig, &'static str>> {
    let mut next = current.clone();
    match request {
        PluginRequest::SetEngineEnabled(enabled) => next.enabled = *enabled,
        PluginRequest::SetSecurityLevel(level, confirmed) => {
            if *level == PluginSecurityLevel::Optimal
                && current.security_level != *level
                && !confirmed
            {
                return Some(Err("降级保护需要明确确认风险"));
            }
            next.security_level = *level;
        }
        _ => return None,
    }
    Some(Ok(next))
}

pub(crate) async fn handle_request(
    root: &Path,
    config: &mut AppConfig,
    worker: &Worker,
    request: PluginRequest,
) {
    let Some(change) = preference_change(&config.settings.plugins, &request) else {
        worker.request(request).await;
        return;
    };
    let next = match change {
        Ok(next) => next,
        Err(error) => {
            worker.notice(error).await;
            worker.request(PluginRequest::Refresh).await;
            return;
        }
    };
    if next == config.settings.plugins {
        worker.request(PluginRequest::Refresh).await;
        return;
    }
    let mut snapshot = config.clone();
    snapshot.settings.plugins = next.clone();
    let root = root.to_owned();
    if matches!(
        tokio::task::spawn_blocking(move || snapshot.save(&root)).await,
        Ok(Ok(()))
    ) {
        config.settings.plugins = next.clone();
        worker
            .configure(next, config.settings.privacy.streamer_mode)
            .await;
    } else {
        worker.notice("插件引擎设置未保存").await;
        worker.request(PluginRequest::Refresh).await;
    }
}

enum Job {
    Request(PluginRequest, u64),
    Configure(PluginsConfig),
}

#[derive(Default)]
struct SendGate {
    revision: u64,
    permit: Option<(i64, SendText, Instant)>,
    host_chat: Option<HostContext>,
}

impl SendGate {
    fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.permit = None;
    }

    fn bind_host(&mut self, chat: Option<(i64, i64)>) {
        if let Some(context) = self.host_chat.take() {
            context.revoke();
        }
        self.host_chat = chat.map(|(account, chat)| HostContext::new(account, chat, None, None));
    }

    fn issue(&mut self, revision: u64, account: i64, send: &SendText) -> bool {
        if revision != self.revision {
            return false;
        }
        self.permit = Some((account, send.clone(), Instant::now()));
        true
    }

    fn consume(&mut self, account: i64, send: &SendText) -> bool {
        self.permit
            .take()
            .is_some_and(|(owner, prepared, created)| {
                owner == account && &prepared == send && created.elapsed() <= PREPARED_LIFETIME
            })
    }
}

/// A bounded dispatch queue for a dedicated runtime thread.
pub(crate) struct Worker {
    inbox: mpsc::Sender<Job>,
    stop: oneshot::Sender<()>,
    joined: JoinHandle<()>,
    out: mpsc::Sender<Update>,
    gate: Arc<Mutex<SendGate>>,
    streamer: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
}

impl Worker {
    pub(crate) async fn start(
        engine: PluginEngine,
        config: PluginsConfig,
        streamer: bool,
        out: mpsc::Sender<Update>,
    ) -> Self {
        let (inbox, receiver) = mpsc::channel(32);
        let (stop, stopping) = oneshot::channel();
        let (published, ready) = oneshot::channel();
        let output = out.clone();
        let gate: Arc<Mutex<SendGate>> = Arc::default();
        let worker_gate = gate.clone();
        let streamer = Arc::new(AtomicBool::new(streamer));
        let worker_streamer = streamer.clone();
        let active = Arc::new(AtomicBool::new(
            config.enabled && engine.snapshots().iter().any(|plugin| plugin.enabled),
        ));
        let worker_active = active.clone();
        let joined = tokio::task::spawn_blocking(move || {
            if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                runtime.block_on(
                    Actor {
                        engine,
                        config,
                        streamer: worker_streamer,
                        active: worker_active,
                        gate: worker_gate,
                        pending: None,
                        out: output,
                    }
                    .run(receiver, stopping, published),
                );
            } else {
                worker_active.store(false, Ordering::Release);
                let _ = output.try_send(Update::Plugin(PluginUpdate::Notice(
                    "无法启动插件工作线程".into(),
                )));
            }
        });
        let _ = ready.await;
        Self {
            inbox,
            stop,
            joined,
            out,
            gate,
            streamer,
            active,
        }
    }

    pub(crate) async fn configure(&self, config: PluginsConfig, streamer: bool) {
        if let Ok(mut gate) = self.gate.lock() {
            gate.invalidate();
            let chat = gate
                .host_chat
                .as_ref()
                .map(|context| (context.account, context.chat));
            gate.bind_host(chat);
        }
        self.streamer.store(streamer, Ordering::Release);
        if self.inbox.send(Job::Configure(config)).await.is_err() {
            self.notice("插件工作线程已停止").await;
        }
    }

    pub(crate) fn invalidate_send(&self) {
        if let Ok(mut gate) = self.gate.lock() {
            gate.invalidate();
        }
    }

    pub(crate) fn bind_host_chat(&self, chat: Option<(i64, i64)>) {
        if let Ok(mut gate) = self.gate.lock() {
            gate.bind_host(chat);
        }
    }

    pub(crate) fn close_host_chat(&self, account: i64, chat: i64) {
        if let Ok(mut gate) = self.gate.lock()
            && gate
                .host_chat
                .as_ref()
                .is_some_and(|context| context.account == account && context.chat == chat)
        {
            gate.bind_host(None);
        }
    }

    pub(crate) fn consume_send(&self, account: i64, send: &SendText) -> bool {
        self.gate
            .lock()
            .is_ok_and(|mut gate| gate.consume(account, send))
    }

    pub(crate) fn requires_prepared(&self) -> bool {
        self.active.load(Ordering::Acquire) && !self.streamer.load(Ordering::Acquire)
    }

    pub(crate) async fn notice(&self, notice: &str) {
        publish(&self.out, PluginUpdate::Notice(notice.into())).await;
    }

    pub(crate) async fn request(&self, request: PluginRequest) {
        let revision = self.gate.lock().map_or(0, |mut gate| {
            if matches!(&request, PluginRequest::PrepareSend(..)) {
                gate.invalidate();
            }
            gate.revision
        });
        if let Err(error) = self.inbox.send(Job::Request(request, revision)).await {
            if let Job::Request(PluginRequest::PrepareSend(account, serial, _), _) = error.0 {
                publish(
                    &self.out,
                    PluginUpdate::PreparedSend(
                        account,
                        serial,
                        None,
                        Some("插件工作线程已停止".into()),
                    ),
                )
                .await;
            }
            self.notice("插件工作线程已停止").await;
        }
    }

    pub(crate) async fn close(self) {
        self.bind_host_chat(None);
        let _ = self.stop.send(());
        let _ = self.joined.await;
    }
}

struct Actor {
    engine: PluginEngine,
    config: PluginsConfig,
    streamer: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
    gate: Arc<Mutex<SendGate>>,
    pending: Option<(u64, InstallPreview)>,
    out: mpsc::Sender<Update>,
}

async fn publish(out: &mpsc::Sender<Update>, update: PluginUpdate) {
    let _ = out.send(Update::Plugin(update)).await;
}

fn scoped_permissions(grants: Vec<PluginGrant>) -> Vec<ScopedPermission> {
    grants
        .into_iter()
        .map(|grant| ScopedPermission {
            permission: grant.permission,
            scope: grant.scope,
            grant: grant.grant,
        })
        .collect()
}

impl Actor {
    async fn run(
        mut self,
        mut jobs: mpsc::Receiver<Job>,
        mut stopping: oneshot::Receiver<()>,
        published: oneshot::Sender<()>,
    ) {
        self.catalog().await;
        let _ = published.send(());
        loop {
            tokio::select! {
                biased;
                _ = &mut stopping => break,
                completion = self.engine.next_host_completion() => {
                    if let Some(completion) = completion {
                        if self.engine.finish_host_completion(completion).await.is_err() {
                            self.notice("无法写入插件宿主操作记录").await;
                        }
                        self.catalog().await;
                    }
                }
                job = jobs.recv() => match job {
                    Some(Job::Configure(config)) => {
                        let changed = self.config != config;
                        self.config = config;
                        if self.streamer() {
                            self.pending = None;
                        }
                        if changed {
                            self.engine.configure(self.config.clone());
                            self.catalog().await;
                        }
                    }
                    Some(Job::Request(request, revision)) => self.handle(request, revision).await,
                    None => break,
                }
            }
        }
    }

    async fn catalog(&self) {
        let snapshots = Arc::new(self.engine.snapshots());
        self.active.store(
            self.config.enabled && snapshots.iter().any(|plugin| plugin.enabled),
            Ordering::Release,
        );
        publish(
            &self.out,
            PluginUpdate::Catalog(self.config.clone(), snapshots),
        )
        .await;
    }

    fn streamer(&self) -> bool {
        self.streamer.load(Ordering::Acquire)
    }

    async fn notice(&self, notice: &str) {
        publish(&self.out, PluginUpdate::Notice(notice.into())).await;
    }

    async fn install(&mut self, serial: u64, grants: Vec<PluginGrant>) -> Result<(), EngineError> {
        let Some((pending_serial, preview)) = self.pending.as_ref() else {
            return Err(EngineError::Invalid);
        };
        if *pending_serial != serial {
            return Err(EngineError::Invalid);
        }
        self.engine
            .install(preview.clone(), scoped_permissions(grants))
            .await?;
        self.pending = None;
        Ok(())
    }

    fn current(&self, revision: u64) -> bool {
        self.gate.lock().is_ok_and(|gate| gate.revision == revision)
    }

    fn host_context(
        &self,
        account: i64,
        chat: i64,
        topic: Option<exd_proto::MessageTopic>,
        message: Option<i64>,
    ) -> Option<HostContext> {
        if self.streamer() {
            return None;
        }
        let gate = self.gate.lock().ok()?;
        let context = gate.host_chat.as_ref()?;
        (context.account == account && context.chat == chat)
            .then(|| context.for_hook(topic, message))
    }

    async fn handle(&mut self, request: PluginRequest, revision: u64) {
        let errors = self.engine.error_count();
        match request {
            PluginRequest::Refresh => self.catalog().await,
            PluginRequest::SetEngineEnabled(_) | PluginRequest::SetSecurityLevel(..) => {
                self.notice("插件引擎设置需由桌面配置保存").await;
            }
            PluginRequest::SetEnabled(id, enabled) => {
                if self.engine.set_enabled(&id, enabled).await.is_err() {
                    self.notice("无法更新插件启用状态").await;
                }
                self.catalog().await;
            }
            PluginRequest::SetPinned(id, pinned) => {
                if self.engine.set_pinned(&id, pinned).await.is_err() {
                    self.notice("无法更新置顶状态").await;
                }
                self.catalog().await;
            }
            PluginRequest::SetConfig(id, config) => {
                if self.engine.update_settings(&id, config).await.is_err() {
                    self.notice("插件设置无效或未保存").await;
                }
                self.catalog().await;
            }
            PluginRequest::SetPermissions(id, grants) => {
                if self
                    .engine
                    .set_permissions(&id, scoped_permissions(grants))
                    .await
                    .is_err()
                {
                    self.notice("权限未保存，请检查授权范围").await;
                }
                self.catalog().await;
            }
            PluginRequest::Inspect(serial, path) => {
                self.pending = None;
                if self.streamer() {
                    self.notice("主播模式下已隐藏插件导入预览").await;
                } else if let Ok(preview) = self.engine.preview_install(&path).await {
                    self.pending = Some((serial, preview.clone()));
                    publish(&self.out, PluginUpdate::Preview(serial, Arc::new(preview))).await;
                } else {
                    self.notice("无法读取或解析插件清单").await;
                    publish(&self.out, PluginUpdate::Installed(serial, false)).await;
                }
            }
            PluginRequest::Discard(serial) => {
                if self.pending.as_ref().is_some_and(|(id, _)| *id == serial) {
                    self.pending = None;
                }
            }
            PluginRequest::Install(serial, grants) => {
                let success = !self.streamer() && self.install(serial, grants).await.is_ok();
                if !success {
                    self.notice("安装未完成，插件审查或授权无效").await;
                }
                publish(&self.out, PluginUpdate::Installed(serial, success)).await;
                self.catalog().await;
            }
            PluginRequest::Audit(serial, plugin, decision) => {
                match self.engine.audit_filtered(plugin, decision).await {
                    Ok(rows) => {
                        publish(&self.out, PluginUpdate::Audit(serial, Arc::new(rows))).await
                    }
                    Err(_) => self.notice("无法读取插件活动日志").await,
                }
            }
            PluginRequest::Input(account, serial, context) => {
                let text = if self.streamer() {
                    context.text
                } else {
                    match self.engine.input_transform(&context).await {
                        Ok(result) => result.text,
                        Err(_) => {
                            self.notice("插件输入预处理未完成").await;
                            context.text
                        }
                    }
                };
                publish(
                    &self.out,
                    PluginUpdate::Input(account, context.chat_id, serial, text),
                )
                .await;
            }
            PluginRequest::PrepareSend(account, serial, send) => {
                let result = if !self.current(revision) {
                    Ok(Prepared::Notice("发送前检查已失效，请重试".into()))
                } else if self.streamer() {
                    Ok(Prepared::Send(send))
                } else {
                    let context = self.host_context(account, send.chat_id, send.topic, None);
                    self.engine.set_host_context(context);
                    let result = prepare_send(&mut self.engine, send).await;
                    self.engine.set_host_context(None);
                    result
                };
                let (prepared, notice) = match result {
                    Ok(Prepared::Send(send)) => {
                        if self
                            .gate
                            .lock()
                            .is_ok_and(|mut gate| gate.issue(revision, account, &send))
                        {
                            (Some(send), None)
                        } else {
                            (None, Some("发送前检查已失效，请重试".into()))
                        }
                    }
                    Ok(Prepared::Notice(notice)) => (
                        None,
                        Some(if self.streamer() {
                            "插件已处理命令".into()
                        } else {
                            notice
                        }),
                    ),
                    Err(_) => (None, Some("插件发送前检查未完成，请重试".into())),
                };
                publish(
                    &self.out,
                    PluginUpdate::PreparedSend(account, serial, prepared, notice),
                )
                .await;
            }
            PluginRequest::Decorate(account, chat, serial, messages) => {
                let started = Instant::now();
                let mut decorations = Vec::with_capacity(messages.len().min(MAX_DECORATIONS));
                for context in messages.into_iter().take(MAX_DECORATIONS) {
                    if !self.streamer()
                        && context.chat_id == chat
                        && started.elapsed() <= DECORATION_BUDGET
                    {
                        let badges = self.engine.decorate(&context).await.unwrap_or_default();
                        decorations.push((context.message_id, badges));
                    } else {
                        decorations.push((context.message_id, Vec::new()));
                    }
                }
                publish(
                    &self.out,
                    PluginUpdate::Decorations(account, chat, serial, Arc::new(decorations)),
                )
                .await;
            }
            PluginRequest::Menu(account, serial, context) => {
                let actions = if self.streamer() {
                    Vec::new()
                } else {
                    self.engine.message_menu(&context).await.unwrap_or_default()
                };
                publish(
                    &self.out,
                    PluginUpdate::Menu(
                        account,
                        context.chat_id,
                        context.message_id,
                        serial,
                        Arc::new(actions),
                    ),
                )
                .await;
            }
            PluginRequest::MenuClick(account, context, action) => {
                if self.current(revision) && !self.streamer() {
                    let binding =
                        self.host_context(account, context.chat_id, None, Some(context.message_id));
                    self.engine.set_host_context(binding);
                    let result = self.engine.menu_click(&context, &action).await;
                    self.engine.set_host_context(None);
                    if let Ok(Some(result)) = result
                        && self.current(revision)
                        && !self.streamer()
                    {
                        self.notice(&result.notice).await;
                    }
                }
            }
        }
        let notices = self.engine.take_notices();
        if self.engine.error_count() != errors || !notices.is_empty() {
            self.catalog().await;
        }
        for notice in notices {
            self.notice(if self.streamer() {
                "插件通知已遮罩"
            } else {
                &notice
            })
            .await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft() -> SendText {
        SendText {
            chat_id: 42,
            topic: None,
            reply_to: None,
            text: "本地测试".into(),
        }
    }

    #[test]
    fn prepared_send_is_bound_to_account_and_single_use() {
        let mut gate = SendGate::default();
        let send = draft();
        assert!(!gate.consume(1, &send));
        assert!(gate.issue(gate.revision, 1, &send));
        assert!(!gate.consume(2, &send));
        assert!(!gate.consume(1, &send));
        assert!(gate.issue(gate.revision, 1, &send));
        assert!(gate.consume(1, &send));
        assert!(!gate.consume(1, &send));
    }

    #[test]
    fn stale_preparation_and_modified_payload_are_rejected() {
        let mut gate = SendGate::default();
        let send = draft();
        let old = gate.revision;
        assert!(gate.issue(old, 1, &send));
        gate.invalidate();
        assert!(!gate.consume(1, &send));
        assert!(!gate.issue(old, 1, &send));
        assert!(gate.issue(gate.revision, 1, &send));
        let mut changed = send.clone();
        changed.chat_id += 1;
        assert!(!gate.consume(1, &changed));
        assert!(!gate.consume(1, &send));
    }

    #[test]
    fn optimal_level_requires_confirmation() {
        let current = PluginsConfig::default();
        let request = PluginRequest::SetSecurityLevel(PluginSecurityLevel::Optimal, false);
        assert!(matches!(
            preference_change(&current, &request),
            Some(Err(_))
        ));
        let request = PluginRequest::SetSecurityLevel(PluginSecurityLevel::Optimal, true);
        assert_eq!(
            preference_change(&current, &request)
                .and_then(Result::ok)
                .map(|value| value.security_level),
            Some(PluginSecurityLevel::Optimal)
        );
    }
}
