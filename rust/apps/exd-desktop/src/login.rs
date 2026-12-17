//! Interactive login reads application credentials from the process environment.
use std::{
    env,
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use exd_privacy::PrivacyLayer;
use exd_proto::{
    ApiCredentials, AuthState, ChatList, ClientError, Command, Event, Reply, TdSession,
};
use exd_store::Store;

use crate::{Result, USAGE, WAIT, diagnostics};

pub(crate) async fn run(mut args: impl Iterator<Item = String>) -> Result {
    let (mut qr, mut account_id) = (false, 1);
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--qr" => qr = true,
            "--account-id" => account_id = args.next().ok_or(USAGE)?.parse()?,
            _ => return Err(USAGE.into()),
        }
    }
    let credentials = application_credentials()?;
    let root = exd_core::data_dir()?;
    reject_workspace_path(&root)?;
    let _logs = diagnostics(&root)?;
    let config = exd_core::AppConfig::load(&root)?;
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
    let mut privacy = PrivacyLayer::new(config.settings.privacy, account, tdlib);
    let result = login(&mut session, &mut privacy, credentials, qr).await;
    let closed = session.close().await;
    result?;
    closed?;
    Ok(())
}

fn application_credentials() -> Result<ApiCredentials> {
    let id =
        env::var("TG_API_ID").map_err(|_| "headless-login requires TG_API_ID and TG_API_HASH")?;
    let hash =
        env::var("TG_API_HASH").map_err(|_| "headless-login requires TG_API_ID and TG_API_HASH")?;
    let id = id
        .parse()
        .map_err(|_| "TG_API_ID must be a positive integer")?;
    ApiCredentials::new(id, hash).map_err(|_| "invalid application credentials".into())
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
                session
                    .initialize(
                        credentials
                            .take()
                            .ok_or("TDLib requested its parameters twice")?,
                        WAIT,
                    )
                    .await?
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
