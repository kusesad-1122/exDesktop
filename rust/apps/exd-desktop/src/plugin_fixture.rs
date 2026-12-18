//! Isolated local conversation using the same plugin hook chain as live sends.
use std::{collections::BTreeMap, path::Path, sync::Arc};

use exd_core::AppConfig;
use exd_plugins::{GuardVerdict, HostFailure, HostOutcome, PluginEngine};
use exd_privacy::{HistoryEntry, PrivacyLayer};
use exd_proto::{
    AuthState, Chat, ChatList, ChatPosition, ChatType, Command, Content, Event, FormattedText,
    Message, Profile, SendText, Sender,
};
use exd_store::{AccountInfo, Store};
use exd_ui::{
    FixtureScene,
    bridge::{Details, HistoryPage, HostChatRequest, Request, Update},
};
use tokio::sync::mpsc;

use crate::{
    Result,
    plugins::{self, Prepared, Worker},
};

const CHAT: i64 = -430;
const HISTORY_MESSAGES: i64 = 10_000;
const EPOCH: i64 = 1_788_320_000;

fn message(id: i64, text: String, is_outgoing: bool) -> Message {
    Message {
        id,
        chat_id: CHAT,
        sender_id: Some(Sender::User {
            user_id: if is_outgoing { 701 } else { 702 },
        }),
        topic_id: None,
        reply_to: None,
        date: EPOCH + id * 60,
        edit_date: 0,
        sending_state: None,
        is_outgoing,
        can_be_saved: true,
        forward_info: None,
        has_reply_markup: false,
        self_destruct_type: None,
        content: Content::Text {
            text: FormattedText {
                text,
                entities: Vec::new(),
            },
        },
    }
}

fn row(message: Message) -> HistoryEntry {
    HistoryEntry::Live {
        message: Box::new(message),
        edit_history: false,
    }
}

async fn history(out: &mpsc::Sender<Update>, messages: &[Message], append: bool) -> Result {
    out.send(Update::History(Arc::new(HistoryPage {
        account: 1,
        chat: CHAT,
        rows: messages.iter().cloned().map(row).collect(),
        folds: Vec::new(),
        append,
        end_reached: true,
    })))
    .await?;
    Ok(())
}

async fn example_send(engine: &mut PluginEngine, text: &str, expected: &str) -> Result<String> {
    let sent = plugins::prepare_send(
        engine,
        SendText {
            chat_id: CHAT,
            topic: None,
            reply_to: None,
            text: text.into(),
        },
    )
    .await?;
    let Prepared::Send(send) = sent else {
        return Err("plugin fixture command failed to produce a send".into());
    };
    if send.text != expected {
        return Err("plugin fixture result did not match the expected transformation".into());
    }
    println!("plugin_fixture hook input={text:?} result={:?}", send.text);
    Ok(send.text)
}

async fn review_fixture(root: &Path, engine: &mut PluginEngine) -> Result {
    let temp = tempfile::tempdir_in(root)?;
    let path = temp.path().join("guard-fixture.lua");
    std::fs::write(
        &path,
        "-- @id guard-fixture\n-- @name 静态审查测试\n-- @description 本地规则验证\n-- reference: debug.getinfo\n",
    )?;
    let preview = engine.preview_install(&path).await?;
    if preview.guard.verdict != GuardVerdict::Block
        || engine.install(preview, Vec::new()).await.is_ok()
    {
        return Err("plugin fixture guard did not reject the reviewed source".into());
    }
    println!("plugin_fixture guard rejected local test source");
    Ok(())
}

pub(crate) async fn run(
    root: &Path,
    mut config: AppConfig,
    mut commands: mpsc::Receiver<Request>,
    out: mpsc::Sender<Update>,
    scene: FixtureScene,
) -> Result {
    let store = Store::open(root.join("fixture-plugins.sqlite3")).await?;
    let account = store
        .account(
            1,
            "本地插件验证".into(),
            root.join("tdlib").display().to_string(),
        )
        .await?;
    let mut privacy =
        PrivacyLayer::new(config.settings.privacy.clone(), account, root.join("tdlib"));
    let mut engine =
        PluginEngine::open(store, root.to_owned(), config.settings.plugins.clone()).await?;
    for id in ["word-calc", "quick-snippets"] {
        engine.set_enabled(id, true).await?;
        engine.update_settings(id, BTreeMap::new()).await?;
    }
    engine.set_pinned("word-calc", true).await?;
    engine.set_pinned("quick-snippets", false).await?;
    let calculated = example_send(&mut engine, "=12*(3+4)", "12*(3+4) = 84").await?;
    let shrug = example_send(&mut engine, "/shrug", "¯\\_(ツ)_/¯").await?;
    let confirmation = example_send(&mut engine, "/ok", "收到，已确认").await?;
    let custom_settings = BTreeMap::from([(
        "snippets".into(),
        serde_json::json!("/local=本地自定义短语"),
    )]);
    engine
        .update_settings("quick-snippets", custom_settings)
        .await?;
    let custom = example_send(&mut engine, "/local", "本地自定义短语").await?;
    engine
        .update_settings("quick-snippets", BTreeMap::new())
        .await?;
    review_fixture(root, &mut engine).await?;
    let (host_sender, mut host_chat) = mpsc::channel::<HostChatRequest>(16);
    engine.set_host_adapter(Arc::new(crate::plugin_host::DesktopHostAdapter::fixture(
        host_sender,
    )));
    let worker = Worker::start(
        engine,
        config.settings.plugins.clone(),
        config.settings.privacy.streamer_mode,
        out.clone(),
    )
    .await;
    let mut messages = vec![
        message(1, "字数统计和快捷短语已经启用。".into(), false),
        message(2, "计算一下十二乘以三加四。".into(), false),
        message(3, calculated, true),
        message(4, "快捷短语也可以在设置中自定义。".into(), false),
        message(5, shrug, true),
        message(6, confirmation, true),
        message(7, custom, true),
    ];
    if scene == FixtureScene::PluginHistory {
        messages.extend((8..=HISTORY_MESSAGES).map(|id| {
            message(
                id,
                format!("本地历史消息 {id} · 字数统计已启用"),
                id % 2 == 0,
            )
        }));
    }
    privacy.ingest_history(&messages).await?;
    let last_id = messages.last().ok_or("missing plugin fixture messages")?.id;
    let chat = Chat {
        id: CHAT,
        title: "exDesktop · 插件验证".into(),
        view_as_topics: false,
        unread_count: 0,
        unread_mentions: 0,
        last_read_inbox_message_id: last_id,
        kind: ChatType::Supergroup { is_channel: false },
        last_message: messages.last().cloned(),
        positions: vec![ChatPosition {
            list: ChatList::Main,
            order: 100,
            is_pinned: true,
            source: None,
        }],
    };
    out.send(Update::Accounts(
        vec![AccountInfo {
            id: 1,
            label: "本地插件验证".into(),
        }],
        1,
    ))
    .await?;
    out.send(Update::Authorization(1, AuthState::Ready)).await?;
    out.send(Update::Profile(
        1,
        Arc::new(Profile {
            id: 701,
            first_name: "插件".into(),
            last_name: "验证".into(),
            phone_number: String::new(),
        }),
    ))
    .await?;
    out.send(Update::Chats(1, Arc::new(vec![chat.clone()])))
        .await?;
    if matches!(
        scene,
        FixtureScene::PluginChat | FixtureScene::PluginHistory | FixtureScene::PluginStreamer
    ) {
        history(&out, &messages, false).await?;
    }
    out.send(Update::Details(
        1,
        CHAT,
        Arc::new(Details {
            topics: Vec::new(),
            hidden: Vec::new(),
            radar: Vec::new(),
        }),
    ))
    .await?;
    out.send(Update::Status("本地插件夹具已就绪".into()))
        .await?;

    let mut next_id = last_id + 1;
    loop {
        let request = tokio::select! {
            request = commands.recv() => request,
            Some(host) = host_chat.recv() => Some(Request::HostChat(host)),
        };
        let Some(request) = request else {
            break;
        };
        match request {
            Request::Shutdown => break,
            Request::Plugin(request) => {
                plugins::handle_request(root, &mut config, &worker, request).await
            }
            Request::SaveConfig(mut next) => {
                next.settings.plugins.clone_from(&config.settings.plugins);
                privacy.configure(next.settings.privacy.clone());
                if next.settings.privacy.streamer_mode != config.settings.privacy.streamer_mode {
                    worker
                        .configure(
                            next.settings.plugins.clone(),
                            next.settings.privacy.streamer_mode,
                        )
                        .await;
                }
                config = *next;
                let snapshot = config.clone();
                let root = root.to_owned();
                tokio::task::spawn_blocking(move || snapshot.save(&root)).await??;
                out.send(Update::Saved).await?;
            }
            Request::Open(_, CHAT) => {
                worker.invalidate_send();
                worker.bind_host_chat(Some((1, CHAT)));
                history(&out, &messages, false).await?;
            }
            Request::CloseChat(account, chat) => {
                worker.invalidate_send();
                worker.close_host_chat(account, chat);
            }
            Request::HostChat(host) => {
                let HostChatRequest {
                    context,
                    mutation,
                    reply,
                } = host;
                let outcome = if context.account == 1
                    && context.chat == CHAT
                    && context.is_current()
                    && !config.settings.privacy.streamer_mode
                    && !reply.is_closed()
                {
                    match privacy.outbound(crate::plugin_host::command(&context, mutation)) {
                        Some(command) => {
                            apply_host_chat(
                                command,
                                &mut privacy,
                                &out,
                                &mut messages,
                                &mut next_id,
                            )
                            .await
                        }
                        None => Err(HostFailure::StaleContext),
                    }
                } else {
                    Err(HostFailure::StaleContext)
                };
                let _ = reply.send(outcome);
            }
            Request::SavedMessages(account) => {
                out.send(Update::OpenChat(account, Arc::new(chat.clone())))
                    .await?;
            }
            Request::Send(account, send) if account == 1 && send.chat_id == CHAT => {
                if !worker.consume_send(account, &send) && worker.requires_prepared() {
                    worker.notice("请先完成插件发送前检查").await;
                    continue;
                }
                let next = message(next_id, send.text, true);
                next_id += 1;
                privacy.ingest_history(std::slice::from_ref(&next)).await?;
                history(&out, std::slice::from_ref(&next), true).await?;
                messages.push(next);
            }
            Request::CheckPaste(account, serial, text) => {
                out.send(Update::Paste(account, serial, privacy.paste_warning(&text)))
                    .await?;
            }
            _ => {}
        }
    }
    worker.close().await;
    let _ = out.send(Update::Stopped).await;
    Ok(())
}

async fn apply_host_chat(
    command: Command,
    privacy: &mut PrivacyLayer,
    out: &mpsc::Sender<Update>,
    messages: &mut Vec<Message>,
    next_id: &mut i64,
) -> HostOutcome {
    match command {
        Command::SendText(send) if send.chat_id == CHAT => {
            let next = message(*next_id, send.text, true);
            *next_id += 1;
            privacy
                .ingest_history(std::slice::from_ref(&next))
                .await
                .map_err(|_| HostFailure::Failed)?;
            history(out, std::slice::from_ref(&next), true)
                .await
                .map_err(|_| HostFailure::Failed)?;
            messages.push(next);
        }
        Command::EditText {
            chat: CHAT,
            message,
            body,
        } => {
            let target = messages
                .iter_mut()
                .find(|item| item.id == message && item.is_outgoing)
                .ok_or(HostFailure::StaleContext)?;
            let content = Content::Text {
                text: FormattedText {
                    text: body,
                    entities: Vec::new(),
                },
            };
            privacy
                .inbound(
                    Event::MessageContent {
                        chat_id: CHAT,
                        message_id: message,
                        new_content: content.clone(),
                    },
                    EPOCH,
                )
                .await
                .map_err(|_| HostFailure::Failed)?;
            target.content = content;
            history(out, messages, false)
                .await
                .map_err(|_| HostFailure::Failed)?;
        }
        Command::DeleteLocalMessage {
            chat: CHAT,
            message,
        } => {
            if !messages
                .iter()
                .any(|item| item.id == message && item.is_outgoing)
            {
                return Err(HostFailure::StaleContext);
            }
            privacy
                .inbound(
                    Event::DeleteMessages {
                        chat_id: CHAT,
                        message_ids: vec![message],
                        is_permanent: true,
                        from_cache: false,
                    },
                    EPOCH,
                )
                .await
                .map_err(|_| HostFailure::Failed)?;
            messages.retain(|item| item.id != message);
            history(out, messages, false)
                .await
                .map_err(|_| HostFailure::Failed)?;
        }
        _ => return Err(HostFailure::Invalid),
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use exd_plugins::{MessageContext, Permission, PermissionGrant};
    use exd_ui::bridge::{PluginGrant, PluginRequest, PluginUpdate};
    use tokio::time::{Duration, timeout};

    async fn observe(
        updates: &mut mpsc::Receiver<Update>,
        mut predicate: impl FnMut(Update) -> bool,
    ) -> Result {
        timeout(Duration::from_secs(5), async {
            while let Some(update) = updates.recv().await {
                if predicate(update) {
                    return Ok(());
                }
            }
            Err("local plugin fixture closed before the expected update".into())
        })
        .await?
    }

    #[tokio::test]
    async fn authorized_plugin_mutations_pass_through_desktop_fixture() -> Result {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("fixture.LUA");
        std::fs::write(
            &path,
            r#"-- @id fixture-chat-host
-- @name Local fixture session permissions
-- @permissions SendMessage, EditDeleteMessage
function on_command(ctx)
    if ctx.raw == "/fixture_send" then
        exd.request("SendMessage", "current", {"authorized fixture text"})
        return {action = "notice", message = "local operation queued"}
    end
end
function on_message_menu(ctx)
    if ctx.is_outgoing then
        return {{id = "edit", title = "Edit local sample"}, {id = "delete", title = "Delete local sample"}}
    end
end
function on_message_menu_click(ctx)
    if ctx.action_id == "edit" then
        exd.request("EditDeleteMessage", "edit", {"updated fixture text"})
    else
        exd.request("EditDeleteMessage", "delete")
    end
end
"#,
        )?;
        let (commands, requested) = mpsc::channel(64);
        let (out, mut updates) = mpsc::channel(128);
        let root = directory.path().to_owned();
        let mut config = AppConfig::default();
        config.settings.privacy.keep_deleted = true;
        config.settings.privacy.edit_history = true;
        let actor = tokio::spawn(async move {
            run(&root, config, requested, out, FixtureScene::PluginChat)
                .await
                .map_err(|error| error.to_string())
        });
        observe(&mut updates, |event| matches!(event, Update::Status(_))).await?;
        commands.send(Request::Open(1, CHAT)).await?;
        commands
            .send(Request::Plugin(PluginRequest::Inspect(1, path)))
            .await?;
        observe(&mut updates, |event| {
            matches!(event, Update::Plugin(PluginUpdate::Preview(1, _)))
        })
        .await?;
        let allow_once = |permission| PluginGrant {
            permission,
            scope: String::new(),
            grant: PermissionGrant::AllowOnce,
        };
        commands
            .send(Request::Plugin(PluginRequest::Install(
                1,
                vec![
                    allow_once(Permission::SendMessage),
                    allow_once(Permission::EditDeleteMessage),
                ],
            )))
            .await?;
        observe(&mut updates, |event| {
            matches!(event, Update::Plugin(PluginUpdate::Installed(1, true)))
        })
        .await?;
        commands
            .send(Request::Plugin(PluginRequest::PrepareSend(
                1,
                2,
                SendText {
                    chat_id: CHAT,
                    topic: None,
                    reply_to: None,
                    text: "/fixture_send".into(),
                },
            )))
            .await?;
        observe(&mut updates, |event| {
            matches!(event, Update::History(page) if page.append && page.rows.iter().any(|row| {
                matches!(row, HistoryEntry::Live { message, .. } if message.id == 8)
            }))
        })
        .await?;
        let store = Store::open(directory.path().join("fixture-plugins.sqlite3")).await?;
        let account = store
            .account(
                1,
                "本地插件验证".into(),
                directory.path().join("tdlib").display().to_string(),
            )
            .await?;
        let archived = account
            .message(CHAT, 8)
            .await?
            .ok_or("host send did not reach local archive")?;
        assert_eq!(archived.snapshot.body, "authorized fixture text");

        let msg = MessageContext {
            chat_id: CHAT,
            message_id: 8,
            text: archived.snapshot.body,
            is_outgoing: true,
        };
        let action = |id: &str, title: &str| exd_plugins::MenuAction {
            plugin_id: "fixture-chat-host".into(),
            action_id: id.into(),
            title: title.into(),
        };
        commands
            .send(Request::Plugin(PluginRequest::MenuClick(
                1,
                msg.clone(),
                action("edit", "Edit local sample"),
            )))
            .await?;
        observe(&mut updates, |event| matches!(event, Update::History(page) if page.rows.iter().any(|row| {
            matches!(row, HistoryEntry::Live { message, .. } if message.id == 8 && message.content.formatted_text().is_some_and(|text| text.text == "updated fixture text"))
        }))).await?;
        commands
            .send(Request::Plugin(PluginRequest::SetPermissions(
                "fixture-chat-host".into(),
                vec![allow_once(Permission::EditDeleteMessage)],
            )))
            .await?;
        commands
            .send(Request::Plugin(PluginRequest::MenuClick(
                1,
                msg,
                action("delete", "Delete local sample"),
            )))
            .await?;
        observe(&mut updates, |event| {
            matches!(event, Update::History(page) if !page.append && !page.rows.iter().any(|row| {
                matches!(row, HistoryEntry::Live { message, .. } if message.id == 8)
            }))
        })
        .await?;
        let archived = account
            .message(CHAT, 8)
            .await?
            .ok_or("local delete lost the protected archive")?;
        assert_eq!(archived.snapshot.body, "updated fixture text");
        assert!(archived.deleted.is_some());
        let grants = store
            .list_plugin_permissions(Some("fixture-chat-host".into()))
            .await?;
        assert_eq!(
            grants.iter().filter(|row| row.decision == "deny").count(),
            2
        );
        commands.send(Request::Shutdown).await?;
        timeout(Duration::from_secs(5), actor)
            .await??
            .map_err(std::io::Error::other)?;
        Ok(())
    }
}
