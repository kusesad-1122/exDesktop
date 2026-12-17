//! Privacy policy integration using typed fixtures and on-disk SQLite records.
use std::{error::Error, fs, path::PathBuf};

use exd_core::Privacy;
use exd_privacy::{
    ChatMask, HistoryEntry, IdMode, LinkFlag, MatchMode, PeerException, PeerKind, PrivacyLayer,
    Radar, RadarRule, Scope, SecretKind, StreamerPolicy, folds, inspect_entities, inspect_link,
    inspect_paste,
};
use exd_proto::{
    ChatAction, ChatSource, Command, Content, Event, File, FormattedText, Message, SendError,
    SendText,
};
use exd_store::{Account, Deletion, Store};
use serde_json::{Value, json};

type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;
const CHAT: i64 = -17;

struct Fixture {
    _temp: tempfile::TempDir,
    store: Store,
    account: Account,
    tdlib: PathBuf,
    layer: PrivacyLayer,
}
async fn setup(policy: Privacy) -> Result<Fixture> {
    let temp = tempfile::tempdir()?;
    let tdlib = temp.path().join("accounts/1/tdlib");
    fs::create_dir_all(&tdlib)?;
    let store = Store::open(temp.path().join("privacy.sqlite3")).await?;
    let account = store
        .account(1, "first".into(), tdlib.to_string_lossy().into_owned())
        .await?;
    let layer = PrivacyLayer::new(policy, account.clone(), tdlib.clone());
    Ok(Fixture {
        _temp: temp,
        store,
        account,
        tdlib,
        layer,
    })
}

fn wire_msg(id: i64, text: &str) -> Value {
    json!({
        "@type":"message",
        "id":id,"chat_id":CHAT,"sender_id":{"@type":"messageSenderUser","user_id":83},
        "topic_id":{"@type":"messageTopicForum","forum_topic_id":9},
        "reply_to":{"@type":"messageReplyToMessage","chat_id":CHAT,"message_id":5},
        "date":100+id,
        "content":{"@type":"messageText","text":{"@type":"formattedText","text":text}},
    })
}

fn text(value: &str) -> Content {
    Content::Text {
        text: FormattedText {
            text: value.into(),
            entities: Vec::new(),
        },
    }
}

fn delete(ids: Vec<i64>, permanent: bool, from_cache: bool) -> Event {
    Event::DeleteMessages {
        chat_id: CHAT,
        message_ids: ids,
        is_permanent: permanent,
        from_cache,
    }
}

#[tokio::test]
async fn five_ghost_rules_and_receipts() -> Result {
    use exd_proto::ReadMode::{ForceRead, Normal};
    let config = Privacy {
        ghost_read: true,
        ghost_typing: true,
        ghost_stories: true,
        ghost_online: true,
        ghost_offline: true,
        ..Privacy::default()
    };
    let f = setup(config.clone()).await?;
    let mut layer = f.layer;
    let read = |mode| Command::ViewMessages {
        chat_id: CHAT,
        message_ids: vec![1],
        mode,
    };
    let typing = || Command::SendChatAction {
        chat_id: CHAT,
        topic: None,
        action: ChatAction::Typing,
    };
    let story = || Command::OpenStory {
        story_poster_chat_id: CHAT,
        story_id: 2,
    };
    assert!(layer.outbound(read(Normal)).is_none());
    assert!(matches!(
        layer.outbound(read(ForceRead)),
        Some(Command::ViewMessages {
            mode: ForceRead,
            ..
        })
    ));
    assert!(layer.outbound(typing()).is_none());
    assert!(layer.outbound(story()).is_none());
    assert!(matches!(
        layer.outbound(Command::SetOnline(true)),
        Some(Command::SetOnline(false))
    ));
    assert!(matches!(
        layer.outbound(Command::SetOnline(false)),
        Some(Command::SetOnline(false))
    ));
    let pending: Message = serde_json::from_value(wire_msg(100, "sent"))?;
    let send = Command::SendText(SendText {
        chat_id: CHAT,
        topic: None,
        reply_to: None,
        text: "send".into(),
    });
    assert!(matches!(layer.outbound(send), Some(Command::SendText(_))));

    let failure = Event::MessageSendFailed {
        message: pending.clone(),
        old_message_id: pending.id,
        error: SendError {
            code: 400,
            message: "test rejection".into(),
        },
    };
    assert!(
        failure
            .receipt()
            .is_some_and(|r| r.matches(&pending) && r.error_code == Some(400))
    );
    assert!(layer.inbound(failure, 100).await?.commands.is_empty());
    assert!(
        layer
            .inbound(
                Event::NewMessage {
                    message: pending.clone()
                },
                101
            )
            .await?
            .commands
            .is_empty()
    );

    let mut confirmed = pending.clone();
    confirmed.id = 201;
    let success = Event::MessageSendSucceeded {
        message: confirmed,
        old_message_id: pending.id,
    };
    assert!(
        success
            .receipt()
            .is_some_and(|r| r.matches(&pending) && r.error_code.is_none())
    );
    let result = layer.inbound(success, 102).await?;
    assert!(matches!(
        result.commands.as_slice(),
        [Command::SetOnline(false)]
    ));

    layer.configure(Privacy::default());
    assert!(layer.outbound(read(Normal)).is_some());
    assert!(layer.outbound(typing()).is_some());
    assert!(layer.outbound(story()).is_some());
    assert!(matches!(
        layer.outbound(Command::SetOnline(true)),
        Some(Command::SetOnline(true))
    ));
    assert!(
        layer
            .inbound(
                Event::MessageSendSucceeded {
                    message: pending,
                    old_message_id: 100
                },
                103
            )
            .await?
            .commands
            .is_empty()
    );
    println!(
        "ghost read, ForceRead, typing, story, online and server-confirmed offline all checked"
    );
    Ok(())
}

#[tokio::test]
async fn archive_edit_merge_and_second_delete() -> Result {
    let mut f = setup(Privacy {
        keep_deleted: true,
        edit_history: true,
        ..Privacy::default()
    })
    .await?;
    let old: Message = serde_json::from_value(wire_msg(10, "first indexed original"))?;
    f.layer
        .inbound(
            Event::NewMessage {
                message: old.clone(),
            },
            110,
        )
        .await?;
    let history = [20, 30, 40, 50]
        .into_iter()
        .map(|id| serde_json::from_value(wire_msg(id, "history entry")))
        .collect::<std::result::Result<Vec<Message>, _>>()?;
    f.layer.ingest_history(&history).await?;

    for (at, body) in [(160, "middle index"), (170, "latest indexed body")] {
        f.layer
            .inbound(
                Event::MessageContent {
                    chat_id: CHAT,
                    message_id: 10,
                    new_content: text(body),
                },
                at + 1,
            )
            .await?;
        let edit = Event::MessageEdited {
            chat_id: CHAT,
            message_id: 10,
            edit_date: at,
        };
        f.layer.inbound(edit.clone(), at + 1).await?;
        f.layer.inbound(edit, at + 2).await?;
    }
    // A markup/metadata-only edit gets its own previous snapshot.
    f.layer
        .inbound(
            Event::MessageEdited {
                chat_id: CHAT,
                message_id: 10,
                edit_date: 175,
            },
            175,
        )
        .await?;
    f.layer.ingest_history(std::slice::from_ref(&old)).await?; // a stale page cannot overwrite a newer revision
    let versions = f.account.edits(CHAT, 10).await?;
    assert_eq!(
        versions
            .iter()
            .map(|v| (v.at, v.body.as_str()))
            .collect::<Vec<_>>(),
        vec![
            (160, "first indexed original"),
            (170, "middle index"),
            (175, "latest indexed body")
        ]
    );
    assert!(f.account.search("original".into(), 20).await?.is_empty());

    for event in [delete(vec![10], true, true), delete(vec![10], false, false)] {
        assert_eq!(f.layer.inbound(event, 180).await?.retained_deletions, 0);
        assert!(
            f.account
                .message(CHAT, 10)
                .await?
                .is_some_and(|m| m.deleted.is_none())
        );
    }
    assert_eq!(
        f.layer
            .inbound(delete(vec![10], true, false), 190)
            .await?
            .retained_deletions,
        1
    );
    assert_eq!(
        f.layer
            .inbound(delete(vec![20, 30], true, false), 191)
            .await?
            .retained_deletions,
        2
    );
    assert_eq!(
        f.layer
            .inbound(delete(vec![10], true, false), 192)
            .await?
            .retained_deletions,
        0
    );
    let mut stale_page = vec![old];
    stale_page.extend(history);
    let rows = f
        .layer
        .merge_page(CHAT, stale_page, None, None, 100)
        .await?;
    assert_eq!(
        rows.iter()
            .map(HistoryEntry::message_id)
            .collect::<Vec<_>>(),
        vec![10, 20, 30, 40, 50]
    );
    let HistoryEntry::Deleted(row) = &rows[0] else {
        return Err("deleted snapshot did not merge".into());
    };
    assert_eq!(row.snapshot.body, "latest indexed body");
    assert_eq!(row.deleted, Some((190, Deletion::Single)));
    assert_eq!(row.metadata.sender_id, Some(83));
    assert_eq!(row.metadata.topic_id, Some(9));
    assert_eq!(row.metadata.reply_to_id, Some(5));
    assert!(rows[0].has_edits());
    assert!(matches!(
        &rows[1..3], [HistoryEntry::Deleted(a), HistoryEntry::Deleted(b)]
            if a.deleted == Some((191, Deletion::AdminBatch)) && b.deleted == a.deleted
    ));
    let other = f
        .store
        .account(2, "second".into(), "another-root".into())
        .await?;
    assert!(other.retained(CHAT, None, None, 100).await?.is_empty());
    assert_eq!(f.layer.purge_deleted(CHAT, Some(10)).await?, 1);
    assert_eq!(f.layer.purge_deleted(CHAT, None).await?, 2);
    assert!(f.account.edits(CHAT, 10).await?.is_empty());
    assert!(f.account.search("latest".into(), 20).await?.is_empty());
    assert_eq!(f.account.search("history".into(), 20).await?.len(), 2);
    println!(
        "archive merge IDs=10,20,30,40,50; three edits; ignored cache and non-permanent deletes; purged retained records and FTS"
    );
    Ok(())
}

#[tokio::test]
async fn retention_without_edit_history_preserves_latest_text() -> Result {
    let mut f = setup(Privacy {
        keep_deleted: true,
        edit_history: false,
        ..Privacy::default()
    })
    .await?;
    f.layer
        .ingest_history(&[serde_json::from_value(wire_msg(10, "old"))?])
        .await?;
    f.layer
        .inbound(
            Event::MessageContent {
                chat_id: CHAT,
                message_id: 10,
                new_content: text("new"),
            },
            200,
        )
        .await?;
    f.layer
        .inbound(
            Event::MessageEdited {
                chat_id: CHAT,
                message_id: 10,
                edit_date: 200,
            },
            200,
        )
        .await?;
    f.layer.inbound(delete(vec![10], true, false), 201).await?;
    assert!(f.account.edits(CHAT, 10).await?.is_empty());
    assert!(
        f.account
            .message(CHAT, 10)
            .await?
            .is_some_and(|m| m.snapshot.body == "new" && m.deleted.is_some())
    );
    Ok(())
}

#[test]
fn paste_and_url_flags_are_structured() -> Result {
    let mnemonic = bip39::Language::English.word_list()[..12].join(" ");
    let samples = [
        ("password = One2Three".into(), SecretKind::Assignment),
        (
            format!("{}:AA{}", 1234567, "b".repeat(31)),
            SecretKind::BotToken,
        ),
        (
            format!("{}{}", "sk-", "fakevalue".repeat(3)),
            SecretKind::ApiKey,
        ),
        (format!("{}{}", "ghp_", "t".repeat(24)), SecretKind::ApiKey),
        (format!("{}{}", "AKIA", "Z".repeat(16)), SecretKind::ApiKey),
        (
            ["-----BEGIN ", "FAKE PRIVATE ", "KEY-----"].concat(),
            SecretKind::PrivateKey,
        ),
        (
            ["eyJfakeheader", "fakepayload", "fakesignature"].join("."),
            SecretKind::Jwt,
        ),
        (mnemonic, SecretKind::Mnemonic),
    ];
    for (input, kind) in samples {
        let warning = inspect_paste(&input).ok_or("expected paste warning")?;
        assert!(warning.kinds.contains(&kind), "missing {kind:?}");
        assert!(!format!("{warning:?}").contains(&input));
    }
    assert!(inspect_paste("see you at the station").is_none());
    let flags = inspect_link(
        "https://telegram.org",
        "https://tеlegrаm.org/?utm_medium=test",
    );
    for flag in [
        LinkFlag::MismatchedDomain,
        LinkFlag::InternationalizedDomain,
        LinkFlag::MixedScripts,
        LinkFlag::TelegramLookalike,
        LinkFlag::Tracking,
    ] {
        assert!(flags.contains(&flag), "missing {flag:?}");
    }
    assert!(inspect_link("telegram.org", "https://telegram.org/about").is_empty());
    assert!(inspect_link("t.me", "https://t.me.evil.test").contains(&LinkFlag::TelegramLookalike));
    assert!(inspect_link("", "https://t.me/bot?startapp=invite_124").contains(&LinkFlag::Tracking));
    assert!(inspect_link("@a", "https://t.me/b").contains(&LinkFlag::MismatchedMention));
    assert!(inspect_link("", "javascript:alert(1)").contains(&LinkFlag::UnsupportedScheme));
    let formatted: FormattedText = serde_json::from_value(json!({
        "text":"🧊 t.me",
        "entities":[{
            "offset":3,"length":4,"type":{"@type":"textEntityTypeTextUrl","url":"https://t.me.evil.test"}
        }]
    }))?;
    assert_eq!(inspect_entities(&formatted)[0].span, 5..9);
    println!(
        "password, bot, API-key, PEM, JWT, mnemonic and IDN/anchor/tracking warnings verified"
    );
    Ok(())
}

#[tokio::test]
async fn radar_scoped_hits_and_flood_metadata() -> Result {
    let mut f = setup(Privacy {
        keyword_radar: true,
        collapse_flood: true,
        ..Privacy::default()
    })
    .await?;
    let rules = vec![
        RadarRule {
            keyword: "alpha".into(),
            scope: Scope::Group,
            mode: MatchMode::Literal,
        },
        RadarRule {
            keyword: "alert".into(),
            scope: Scope::Group,
            mode: MatchMode::WholeWord,
        },
        RadarRule {
            keyword: r"case-\d+".into(),
            scope: Scope::Group,
            mode: MatchMode::Regex,
        },
        RadarRule {
            keyword: "ALPHA".into(),
            scope: Scope::Channel,
            mode: MatchMode::WholeWord,
        },
        RadarRule {
            keyword: "alpha".into(),
            scope: Scope::Private,
            mode: MatchMode::Regex,
        },
    ];
    f.layer.set_radar(Radar::compile(rules)?);
    f.layer.inbound(serde_json::from_value(json!({
        "@type":"updateNewChat","chat":{
            "id":CHAT,"type":{"@type":"chatTypeSupergroup","is_channel":false},"title":"group"
        }
    }))?, 100).await?;
    let message: Message = serde_json::from_value(wire_msg(35, "АLPНА alert CASE-555"))?;
    let event = Event::NewMessage { message };
    let first = f.layer.inbound(event.clone(), 101).await?;
    assert_eq!(first.radar.len(), 3);
    assert_eq!(f.account.hits(CHAT, 10).await?.len(), 3);
    assert!(f.layer.inbound(event, 102).await?.radar.is_empty());
    let partial: Message = serde_json::from_value(wire_msg(36, "alerts"))?;
    assert!(
        f.layer
            .inbound(Event::NewMessage { message: partial }, 103)
            .await?
            .radar
            .is_empty()
    );

    let mut seq: Vec<Message> = (40..=44)
        .map(|id| {
            serde_json::from_value(wire_msg(id, if id == 42 { "repEatr!!" } else { "repeatR" }))
        })
        .collect::<std::result::Result<_, _>>()?;
    for message in &mut seq {
        message.reply_to = None;
    }
    let run = f.layer.fold_history(CHAT, &seq);
    assert_eq!(
        (run[0].first_id, run[0].last_id, run[0].hidden_count),
        (40, 44, 4)
    );
    seq[3].date += 301;
    assert!(folds(&seq).is_empty());
    println!(
        "three distinct group matches persisted once, other scopes excluded; five-message fold and time-window break verified"
    );
    Ok(())
}

fn photo(id: i64, file: &Value, view_once: bool) -> Result<Message> {
    let mut wire = wire_msg(id, "");
    wire["content"] = json!({
        "@type":"messagePhoto",
        "photo":{"sizes":[{"photo":file,"width":640,"height":480}]},
        "caption":{"text":"photo"}
    });
    if view_once {
        wire["self_destruct_type"] = json!({"@type":"messageSelfDestructTypeImmediately"});
    }
    Ok(serde_json::from_value(wire)?)
}

#[tokio::test]
async fn ttl_hooks_transfer_media_and_ad_filter_hides_promotion() -> Result {
    let mut f = setup(Privacy {
        save_ttl: true,
        block_ads: true,
        ..Privacy::default()
    })
    .await?;
    let wire = json!({
        "@type":"file","id":11,"size":12,"expected_size":12,
        "local":{"path":"","can_be_downloaded":true,"is_downloading_active":false,"is_downloading_completed":false,"downloaded_size":0}
    });
    let normal = Event::NewMessage {
        message: photo(51, &wire, false)?,
    };
    assert!(f.layer.inbound(normal, 150).await?.commands.is_empty());
    let once = Event::NewMessage {
        message: photo(52, &wire, true)?,
    };
    let result = f.layer.inbound(once.clone(), 151).await?;
    assert!(matches!(result.commands.as_slice(), [Command::DownloadFile(d)] if d.file_id == 11));
    assert!(f.layer.inbound(once, 152).await?.commands.is_empty());
    let file = f.tdlib.join("photo.bin");
    fs::write(&file, b"test-content")?;
    let mut updated: File = serde_json::from_value(wire)?;
    updated.local.path = file.to_string_lossy().into_owned();
    updated.local.is_downloading_completed = true;
    updated.local.downloaded_size = 12;
    let saved = f
        .layer
        .inbound(Event::File { file: updated }, 153)
        .await?
        .saved_media;
    assert_eq!(saved.len(), 1);
    assert_eq!(fs::read(&saved[0].path)?, b"test-content");
    assert_eq!(
        saved[0].path.file_name().and_then(|s| s.to_str()),
        Some("-17-52.jpg")
    );

    assert!(
        f.layer
            .outbound(Command::GetSponsoredMessages(CHAT))
            .is_none()
    );
    let sponsor: Event = serde_json::from_value(json!({
        "@type":"updateChatPosition","chat_id":CHAT,
        "position":{"list":{"@type":"chatListMain"},"order":"42","is_pinned":false,"source":{"@type":"chatSourceMtprotoProxy"}}
    }))?;
    let blocked = f.layer.inbound(sponsor.clone(), 154).await?;
    assert!(
        matches!(blocked.event, Some(Event::ChatPosition { position, .. }) if position.order == 0 && position.source.is_none())
    );
    f.layer.configure(Privacy {
        block_ads: false,
        ..Privacy::default()
    });
    assert!(
        f.layer
            .outbound(Command::GetSponsoredMessages(CHAT))
            .is_some()
    );
    let allowed = f.layer.inbound(sponsor, 155).await?;
    assert!(
        matches!(allowed.event, Some(Event::ChatPosition { position, .. }) if position.source == Some(ChatSource::MtprotoProxy))
    );
    println!(
        "TTL media copied byte-for-byte from native cache fixture; sponsored request and proxy promotion filtered"
    );
    Ok(())
}

#[test]
fn streamer_masks_with_per_peer_exceptions() {
    let mut rules = StreamerPolicy {
        active: true,
        everywhere: true,
        id: IdMode::Middle,
        groups: ChatMask {
            avatar: true,
            ..ChatMask::default()
        },
        mute_notifications: true,
        ..StreamerPolicy::default()
    };
    assert_eq!(rules.mask_id("12345678"), "12••••78");
    assert_eq!(rules.mask_phone("+1 234", true).as_deref(), Some("+1 •••"));
    assert!(rules.notifications_muted());
    assert!(rules.chat_mask(CHAT, PeerKind::Group, false).avatar);
    rules.full = true;
    rules.exceptions.insert(CHAT, PeerException::Shown);
    assert_eq!(
        rules.chat_mask(CHAT, PeerKind::Group, false),
        ChatMask::default()
    );
    assert!(rules.chat_mask(CHAT - 1, PeerKind::Channel, false).text);
    assert!(rules.mask_phone("+1 234", true).is_none());
}
