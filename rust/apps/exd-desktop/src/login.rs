//! Interactive login resolves Telegram application credentials from env, build, or local config.
use std::{
    env,
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use exd_core::Credentials;
use exd_privacy::PrivacyLayer;
use exd_proto::{
    ApiCredentials, AuthState, ChatList, ClientError, Command, Event, Reply, TdSession,
};
use exd_store::Store;

use crate::{Result, USAGE, WAIT, diagnostics};

fn parse_credentials(id: Option<&str>, hash: Option<&str>) -> Option<ApiCredentials> {
    let id = id?.trim().parse::<i32>().ok()?;
    let hash = hash?.trim();
    ApiCredentials::new(id, hash.to_owned()).ok()
}

fn resolve_from(
    runtime: Option<ApiCredentials>,
    baked: Option<ApiCredentials>,
    saved: &Credentials,
) -> Option<ApiCredentials> {
    let persisted = saved
        .telegram_api_id
        .zip(saved.telegram_api_hash.as_deref())
        .and_then(|(id, hash)| ApiCredentials::new(id, hash.trim().to_owned()).ok());
    runtime.or(baked).or(persisted)
}

pub(crate) fn resolve_credentials(saved: &Credentials) -> Option<ApiCredentials> {
    let runtime = parse_credentials(
        env::var("TG_API_ID").ok().as_deref(),
        env::var("TG_API_HASH").ok().as_deref(),
    )
    .or_else(|| {
        parse_credentials(
            env::var("TDESKTOP_API_ID").ok().as_deref(),
            env::var("TDESKTOP_API_HASH").ok().as_deref(),
        )
    });
    let baked =
        parse_credentials(option_env!("TG_API_ID"), option_env!("TG_API_HASH")).or_else(|| {
            parse_credentials(
                option_env!("TDESKTOP_API_ID"),
                option_env!("TDESKTOP_API_HASH"),
            )
        });
    resolve_from(runtime, baked, saved)
}

pub(crate) async fn run(mut args: impl Iterator<Item = String>) -> Result {
    let (mut qr, mut account_id) = (false, 1);
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--qr" => qr = true,
            "--account-id" => account_id = args.next().ok_or(USAGE)?.parse()?,
            _ => return Err(USAGE.into()),
        }
    }
    let root = exd_core::data_dir()?;
    reject_workspace_path(&root)?;
    let mut config = exd_core::AppConfig::load(&root)?;
    let credentials = resolve_credentials(&config.credentials)
        .ok_or("headless-login requires TG_API_ID and TG_API_HASH")?;
    let _logs = diagnostics(&root)?;
    let store = Store::open(root.join("store.sqlite3")).await?;
    let mut session = TdSession::open_account(&root, account_id).await?;
    let tdlib = session
        .tdlib_dir()
        .ok_or("missing account path")?
        .to_owned();
    let account = store
        .account(
            account_id,
            format!("account-{account_id}"),
            tdlib.to_string_lossy().into_owned(),
        )
        .await?;
    let mut privacy = PrivacyLayer::new(config.settings.privacy.clone(), account, tdlib);
    let result = login(
        &mut session,
        &mut privacy,
        &root,
        &mut config,
        credentials,
        qr,
    )
    .await;
    let closed = session.close().await;
    result?;
    closed?;
    Ok(())
}

pub(crate) fn reject_workspace_path(root: &Path) -> Result {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .ok_or("missing checkout root")?;
    let full = absolute_without_creation(root)?;
    if full.starts_with(workspace) || full.ancestors().any(|parent| parent.join(".git").exists()) {
        return Err("set EXD_DATA_DIR outside a Git checkout for real login".into());
    }
    Ok(())
}

fn absolute_without_creation(root: &Path) -> Result<PathBuf> {
    let absolute = std::path::absolute(root)?;
    for parent in absolute.ancestors() {
        if let Ok(canonical) = parent.canonicalize() {
            return Ok(canonical.join(absolute.strip_prefix(parent)?));
        }
    }
    Err("could not resolve the account directory".into())
}

async fn login(
    session: &mut TdSession,
    privacy: &mut PrivacyLayer,
    root: &Path,
    config: &mut exd_core::AppConfig,
    credentials: ApiCredentials,
    qr: bool,
) -> Result {
    let mut credentials = Some(credentials);
    session.call(Command::GetAuthorizationState, WAIT).await?;
    loop {
        let event = tokio::time::timeout(Duration::from_secs(300), session.receive())
            .await??
            .ok_or("TDLib closed before authorization")?;
        let event = privacy.handle_event(session, event, now(), WAIT).await?;
        let Some(Event::Authorization {
            authorization_state,
        }) = event.event
        else {
            continue;
        };
        match authorization_state {
            AuthState::WaitTdlibParameters => {
                let keys = credentials
                    .take()
                    .ok_or("TDLib requested its parameters twice")?;
                session.initialize(keys.clone(), WAIT).await?;
                if config.credentials.telegram_api_id != Some(keys.id())
                    || config.credentials.telegram_api_hash.as_deref() != Some(keys.hash())
                {
                    config.credentials.telegram_api_id = Some(keys.id());
                    config.credentials.telegram_api_hash = Some(keys.hash().to_owned());
                    let _ = config.save(root);
                }
            }
            AuthState::WaitPhoneNumber if qr => submit(session, Command::RequestQrCode).await?,
            AuthState::WaitPhoneNumber => {
                submit(
                    session,
                    Command::SetPhoneNumber(prompt("Phone (+country code): ")?),
                )
                .await?
            }
            AuthState::WaitCode => submit(session, Command::CheckCode(prompt("Code: ")?)).await?,
            AuthState::WaitEmailAddress => {
                submit(
                    session,
                    Command::SetEmailAddress(prompt("Verification email: ")?),
                )
                .await?
            }
            AuthState::WaitEmailCode => {
                submit(session, Command::CheckEmailCode(prompt("Email code: ")?)).await?
            }
            AuthState::WaitOtherDeviceConfirmation { link } => println!("QR login URL {link}"),
            AuthState::WaitPassword { .. } => {
                let secret = rpassword::prompt_password("Two-factor password: ")?;
                submit(session, Command::CheckPassword(secret)).await?;
            }
            AuthState::Ready => return titles(session, privacy).await,
            AuthState::LoggingOut | AuthState::Closing | AuthState::Closed => {
                return Err("TDLib exited before login".into());
            }
            AuthState::WaitRegistration | AuthState::Other => {
                return Err("authorization requires an unsupported interactive step".into());
            }
        }
    }
}

async fn submit(session: &TdSession, command: Command) -> Result {
    match session.call(command, WAIT).await? {
        Reply::Ok => Ok(()),
        _ => Err("unexpected TDLib authentication response".into()),
    }
}

async fn titles(session: &mut TdSession, privacy: &mut PrivacyLayer) -> Result {
    for _ in 0..16 {
        let Reply::Chats(ids) =
            request(session, privacy, Command::GetChats(ChatList::Main, 20)).await?
        else {
            return Err("unexpected TDLib chat list response".into());
        };
        if ids.len() >= 20 {
            break;
        }
        match request(session, privacy, Command::LoadChats(ChatList::Main, 20)).await {
            Ok(Reply::Ok) => {}
            Err(error)
                if matches!(
                    error.downcast_ref::<ClientError>(),
                    Some(ClientError::Td { code: 404, .. })
                ) =>
            {
                break;
            }
            Ok(_) => return Err("unexpected TDLib loadChats response".into()),
            Err(error) => return Err(error),
        }
    }
    let Reply::Chats(ids) =
        request(session, privacy, Command::GetChats(ChatList::Main, 20)).await?
    else {
        return Err("unexpected TDLib chat list response".into());
    };
    for id in ids.into_iter().take(20) {
        if let Reply::Chat(mut chat) = request(session, privacy, Command::GetChat(id)).await?
            && privacy.filter_chat(&mut chat)
        {
            let sanitized: String = chat
                .title
                .chars()
                .map(|ch| if ch.is_control() { ' ' } else { ch })
                .collect();
            println!("{sanitized}");
        }
    }
    Ok(())
}

// Keep the bounded account inbox moving while awaiting chat loading or metadata.
async fn request(
    session: &mut TdSession,
    privacy: &mut PrivacyLayer,
    command: Command,
) -> Result<Reply> {
    let command = privacy
        .outbound(command)
        .ok_or("command suppressed by privacy settings")?;
    let requests = session.requests();
    let result = requests.call(command, WAIT);
    tokio::pin!(result);
    loop {
        tokio::select! {
            reply = &mut result => return Ok(reply?),
            update = session.receive() => {
                let event = update?.ok_or("TDLib closed while loading chats")?;
                privacy.handle_event(session, event, now(), WAIT).await?;
            }
        }
    }
}

fn prompt(label: &str) -> Result<String> {
    print!("{label}");
    io::stdout().flush()?;
    let mut value = String::new();
    if io::stdin().read_line(&mut value)? == 0 || value.trim().is_empty() {
        return Err("cancelled terminal input".into());
    }
    Ok(value.trim().to_owned())
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_resolution_prefers_runtime_then_baked_then_persisted() {
        let saved = Credentials {
            telegram_api_id: Some(300),
            telegram_api_hash: Some("c".repeat(32)),
            ..Credentials::default()
        };
        let baked = ApiCredentials::new(200, "b".repeat(32)).ok();
        let runtime = ApiCredentials::new(100, "a".repeat(32)).ok();

        let first = resolve_from(runtime.clone(), baked.clone(), &saved);
        assert_eq!(first.as_ref().map(ApiCredentials::id), Some(100));

        let second = resolve_from(None, baked, &saved);
        assert_eq!(second.as_ref().map(ApiCredentials::id), Some(200));

        let third = resolve_from(None, None, &saved);
        assert_eq!(third.as_ref().map(ApiCredentials::id), Some(300));
        assert_eq!(
            third.as_ref().map(ApiCredentials::hash),
            Some("c".repeat(32).as_str())
        );

        let invalid = Credentials {
            telegram_api_id: Some(300),
            telegram_api_hash: Some("short".into()),
            ..Credentials::default()
        };
        assert!(resolve_from(None, None, &invalid).is_none());
        assert!(parse_credentials(Some("  42 "), Some(&"0".repeat(32))).is_some());
        assert!(parse_credentials(Some(""), Some(&"0".repeat(32))).is_none());
    }
}
