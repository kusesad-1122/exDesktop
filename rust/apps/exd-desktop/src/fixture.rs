//! Deterministic local data for the real GUI and its GPU benchmark.
use std::{path::Path, sync::Arc};

use exd_core::AppConfig;
use exd_privacy::{HistoryEntry, PrivacyLayer};
use exd_proto::{
    AuthState, Chat, ChatList, ChatPosition, ChatType, Content, Event, FormattedText, ForwardInfo,
    Message, MessageOrigin, MessageReplyTo, Profile, Sender, TextEntity, TextEntityType,
};
use exd_store::{Account, AccountInfo, Store};
use exd_ui::bridge::{Details, HistoryPage, Request, Update};
use tokio::sync::mpsc;

use crate::media::{ServiceCommand, Started};

const CHAT: i64 = -410;
const COUNT: i64 = 10_000;
const TOO_OLD: i64 = 1_788_320_000;

fn message(id: i64) -> Message {
    let mut entities = Vec::new();
    let body=match id {
        10_000 => "收到。我先核对主屏刷新率，然后把原始数据留在报告里。".into(),
        9_999 => "中文输入与代码字体检查 · Hello, Metal! 🧪\n\u{60}\u{60}\u{60}rust\nlet frames = 120;\nlet deadline = 1.0 / frames;\n\u{60}\u{60}\u{60}".into(),
        9_998 => {
            entities.push(TextEntity {offset:0,length:4,kind:TextEntityType::TextUrl {url:"https://t.me.example.test/?utm_source=fixture".into()}});
            "t.me · 安全提示演示。点击链接查看目的域名。".into()
        }
        9_997 => "已删除的测试消息。仅保留在本机。".into(),
        9_996 => "**本机验证**已更新 ✦ *both modes*。".into(),
        9_995 => "这里有一段 ||剧透文字||，点击后显示。".into(),
        9_980..=9_985 => "👏👏👏".into(),
        _ => ({
            let samples=[
                "设计稿已经同步。今天先确认边距、字体和输入状态。",
                "Seen on the main display. I will attach the measured frame times.",
                "这段会保留到下次复查。有变动时在这里回复。",
                "窗口重新打开后，继续从同一条消息审阅。",
                "检查已经完成，接下来核对编辑历史和雷达记录。",
                "Looks good. I have one more test to run with the archive.",
            ];
            samples[id as usize % samples.len()]
        }).into(),
    };
    Message {
        id,
        chat_id: CHAT,
        sender_id: Some(Sender::User {
            user_id: if (9_980..=9_985).contains(&id) {
                405
            } else {
                701 + id % 4
            },
        }),
        topic_id: None,
        reply_to: (id == COUNT).then_some(MessageReplyTo::Message {
            chat_id: CHAT,
            message_id: COUNT - 1,
        }),
        date: TOO_OLD + id * 7,
        edit_date: if id == 9996 { TOO_OLD + 70_000 } else { 0 },
        sending_state: None,
        is_outgoing: id % 4 == 0,
        can_be_saved: true,
        forward_info: (id == 9998).then_some(ForwardInfo {
            origin: MessageOrigin::Hidden {
                sender_name: "工程台 · 测试".into(),
            },
        }),
        has_reply_markup: false,
        self_destruct_type: None,
        content: Content::Text {
            text: FormattedText {
                text: body,
                entities,
            },
        },
    }
}

pub(crate) async fn run(
    root: &Path,
    config: AppConfig,
    mut commands: mpsc::Receiver<Request>,
    out: mpsc::Sender<Update>,
    open_chat: bool,
) -> crate::Result {
    let store = Store::open(root.join("fixture.sqlite3")).await?;
    let account = store
        .account(
            1,
            "本地测试".into(),
            root.join("tdlib").display().to_string(),
        )
        .await?;
    let mut privacy =
        PrivacyLayer::new(config.settings.privacy, account.clone(), root.join("tdlib"));
    let mut seed = message(9996);
    seed.content = Content::Text {
        text: FormattedText {
            text: "初稿：先检查光标定位。".into(),
            entities: Vec::new(),
        },
    };
    privacy.ingest_history(&[seed, message(9997)]).await?;
    privacy
        .inbound(
            Event::MessageContent {
                chat_id: CHAT,
                message_id: 9996,
                new_content: message(9996).content,
            },
            TOO_OLD + 70_001,
        )
        .await?;
    privacy
        .inbound(
            Event::MessageEdited {
                chat_id: CHAT,
                message_id: 9996,
                edit_date: TOO_OLD + 70_002,
            },
            TOO_OLD + 70_002,
        )
        .await?;
    privacy
        .inbound(
            Event::DeleteMessages {
                chat_id: CHAT,
                message_ids: vec![9997],
                is_permanent: true,
                from_cache: false,
            },
            TOO_OLD + 70_004,
        )
        .await?;
    let chats = Arc::new(
        [
            (
                "exDesktop · 渲染工作台",
                ChatType::Supergroup { is_channel: false },
            ),
            (
                "exDesktop · 开发与讨论",
                ChatType::Supergroup { is_channel: false },
            ),
            ("设计评审", ChatType::Private),
            ("性能基线", ChatType::Supergroup { is_channel: true }),
            ("安全复核", ChatType::Private),
            ("版本发布", ChatType::Supergroup { is_channel: true }),
            ("收藏夹", ChatType::Private),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (title, kind))| Chat {
            id: CHAT - i as i64,
            title: title.into(),
            view_as_topics: false,
            unread_count: [0, 4, 2, 0, 0, 1, 0][i],
            unread_mentions: i32::from(i == 1),
            last_read_inbox_message_id: 9989,
            kind,
            last_message: Some(message(COUNT - 3 - i as i64)),
            positions: vec![ChatPosition {
                list: ChatList::Main,
                order: 200 - i as i64,
                is_pinned: i == 0,
                source: None,
            }],
        })
        .collect::<Vec<_>>(),
    );
    out.send(Update::Accounts(
        vec![AccountInfo {
            id: 1,
            label: "本地测试".into(),
        }],
        1,
    ))
    .await?;
    out.send(Update::Authorization(1, AuthState::Ready)).await?;
    out.send(Update::Chats(1, chats.clone())).await?;
    out.send(Update::Profile(
        1,
        Arc::new(Profile {
            id: 410701,
            first_name: "验证".into(),
            last_name: "账号".into(),
            phone_number: "+1 202 555 0100".into(),
        }),
    ))
    .await?;
    if open_chat {
        page(&account, &out, CHAT).await?;
    }
    out.send(Update::Status("本地 SQLite 测试夹具已就绪".into()))
        .await?;
    while let Some(command) = commands.recv().await {
        match command {
            Request::Shutdown => break,
            Request::SaveConfig(cfg) => {
                privacy.configure(cfg.settings.privacy.clone());
                let root = root.to_owned();
                tokio::task::spawn_blocking(move || cfg.save(&root)).await??;
                out.send(Update::Saved).await?;
            }
            Request::CheckPaste(id, serial, text) => {
                out.send(Update::Paste(id, serial, privacy.paste_warning(&text)))
                    .await?
            }
            Request::Edits(id, chat, message) => {
                out.send(Update::Edits(
                    id,
                    chat,
                    message,
                    Arc::new(account.edits(chat, message).await?),
                ))
                .await?
            }
            Request::Purge(id, chat, msg) => {
                privacy.purge_deleted(chat, msg).await?;
                out.send(Update::Purged(id, chat, msg)).await?;
            }
            Request::PurgeAll(id) => {
                account.purge_all_deleted().await?;
                out.send(Update::PurgedAll(id)).await?;
            }
            Request::Open(_, chat) => page(&account, &out, chat).await?,
            Request::SavedMessages(id) => {
                if let Some(chat) = chats.last() {
                    out.send(Update::OpenChat(id, Arc::new(chat.clone())))
                        .await?;
                }
            }
            Request::Read(..) | Request::Typing(..) | Request::CloseChat(..) => {}
            Request::MediaSync(..)
            | Request::MediaControl(..)
            | Request::MediaSave(..)
            | Request::DownloadMedia(..) => {}
            _ => {
                out.send(Update::Status("本地夹具保持离线。".into()))
                    .await?
            }
        }
    }
    let _ = out.send(Update::Stopped).await;
    Ok(())
}

pub(crate) async fn run_media(
    root: &Path,
    config: AppConfig,
    mut commands: mpsc::Receiver<Request>,
    out: mpsc::Sender<Update>,
) -> crate::Result {
    let samples = crate::media_fixture::Samples::prepare()?;
    let messages = samples.messages();
    let store = Store::open(root.join("fixture-media.sqlite3")).await?;
    let account = store
        .account(
            1,
            "本地媒体".into(),
            root.join("tdlib").display().to_string(),
        )
        .await?;
    let mut privacy = PrivacyLayer::new(
        config.settings.privacy.clone(),
        account.clone(),
        root.join("tdlib"),
    );
    privacy.ingest_history(&messages).await?;
    let chat = Chat {
        id: crate::media_fixture::CHAT,
        title: "exDesktop · 媒体验证".into(),
        view_as_topics: false,
        unread_count: 0,
        unread_mentions: 0,
        last_read_inbox_message_id: i64::try_from(messages.len()).unwrap_or(0),
        kind: ChatType::Supergroup { is_channel: false },
        last_message: messages.last().cloned(),
        positions: vec![ChatPosition {
            list: ChatList::Main,
            order: 200,
            is_pinned: true,
            source: None,
        }],
    };
    let chats = Arc::new(vec![chat.clone()]);
    let rows: Vec<HistoryEntry> = messages
        .into_iter()
        .map(|message| HistoryEntry::Live {
            message: Box::new(message),
            edit_history: false,
        })
        .collect();
    out.send(Update::Accounts(
        vec![AccountInfo {
            id: 1,
            label: "本地媒体".into(),
        }],
        1,
    ))
    .await?;
    out.send(Update::Authorization(1, AuthState::Ready)).await?;
    out.send(Update::Chats(1, chats.clone())).await?;
    out.send(Update::Profile(
        1,
        Arc::new(Profile {
            id: 410701,
            first_name: "媒体".into(),
            last_name: "验证".into(),
            phone_number: "+1 202 555 0100".into(),
        }),
    ))
    .await?;
    let cache_bytes = usize::try_from(config.settings.media_cache_mib)
        .unwrap_or(64)
        .saturating_mul(1024 * 1024);
    let Started {
        handle,
        mut downloads,
        joined,
    } = crate::media::start(root.to_owned(), cache_bytes, out.clone());
    out.send(Update::History(Arc::new(HistoryPage {
        account: 1,
        chat: chat.id,
        rows,
        folds: Vec::new(),
        append: false,
        end_reached: true,
    })))
    .await?;
    out.send(Update::Details(
        1,
        chat.id,
        Arc::new(Details {
            topics: Vec::new(),
            hidden: Vec::new(),
            radar: Vec::new(),
        }),
    ))
    .await?;
    out.send(Update::Status("本地媒体测试夹具已就绪".into()))
        .await?;
    loop {
        tokio::select! {
            command = commands.recv() => match command {
                Some(Request::Shutdown) | None => break,
                Some(Request::MediaSync(sync)) => {
                    handle.command(ServiceCommand::Sync(sync)).await;
                }
                Some(Request::MediaControl(control)) => {
                    handle.command(ServiceCommand::Control(control)).await;
                }
                Some(Request::MediaSave(save)) => {
                    handle.command(ServiceCommand::Save(save)).await;
                }
                Some(Request::SaveConfig(cfg)) => {
                    privacy.configure(cfg.settings.privacy.clone());
                    let root = root.to_owned();
                    tokio::task::spawn_blocking(move || cfg.save(&root)).await??;
                    out.send(Update::Saved).await?;
                }
                Some(Request::Read(..)) | Some(Request::Typing(..)) | Some(Request::CloseChat(..)) => {}
                Some(Request::DownloadMedia(..)) => {}
                Some(Request::Open(_, chat_id)) if chat_id != chat.id => {
                    let mut welcome = messages_welcome(chat_id);
                    welcome.chat_id = chat_id;
                    out.send(Update::History(Arc::new(HistoryPage {
                        account: 1,
                        chat: chat_id,
                        rows: vec![HistoryEntry::Live {
                            message: Box::new(welcome),
                            edit_history: false,
                        }],
                        folds: Vec::new(),
                        append: false,
                        end_reached: true,
                    })))
                    .await?;
                }
                Some(_) => {}
            },
            Some((_account, _file_id)) = downloads.recv() => {}
        }
    }
    handle.command(ServiceCommand::Shutdown).await;
    let _ = joined.await;
    let _ = out.send(Update::Stopped).await;
    Ok(())
}

fn messages_welcome(chat_id: i64) -> exd_proto::Message {
    let mut message = message(1);
    message.chat_id = chat_id;
    message
}

async fn page(account: &Account, out: &mpsc::Sender<Update>, chat: i64) -> crate::Result {
    let mut rows = Vec::new();
    let mut folds = Vec::new();
    if chat == CHAT {
        let deleted = account.message(chat, 9997).await?;
        let edited = !account.edits(chat, 9996).await?.is_empty();
        rows.reserve(COUNT as usize);
        for id in 1..=COUNT {
            if id == 9997 {
                rows.extend(deleted.clone().map(HistoryEntry::Deleted));
            } else {
                rows.push(HistoryEntry::Live {
                    edit_history: edited && id == 9996,
                    message: Box::new(message(id)),
                });
            }
        }
        folds = exd_privacy::folds(&(9980..=9985).map(message).collect::<Vec<_>>());
    } else {
        let mut welcome = message(1);
        welcome.chat_id = chat;
        rows.push(HistoryEntry::Live {
            message: Box::new(welcome),
            edit_history: false,
        });
    }
    out.send(Update::History(Arc::new(HistoryPage {
        account: 1,
        chat,
        rows,
        folds,
        append: false,
        end_reached: true,
    })))
    .await?;
    out.send(Update::Details(
        1,
        chat,
        Arc::new(Details {
            topics: Vec::new(),
            hidden: Vec::new(),
            radar: Vec::new(),
        }),
    ))
    .await?;
    Ok(())
}
