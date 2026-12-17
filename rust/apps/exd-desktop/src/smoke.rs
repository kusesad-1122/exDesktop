//! Offline smoke test with two native TDLib instances and isolated storage.
use std::{error::Error, net::SocketAddr, path::Path};

use exd_core::{Privacy, ProxyConfig};
use exd_privacy::PrivacyLayer;
use exd_proto::{
    ApiCredentials, AuthState, Command, Content, Event, FormattedText, Message, MtprotoProxy,
    ReadMode, Reply, Sender, TdSession,
};
use exd_store::Store;
use exd_tgws::{Gateway, Proxy, Secret, Summary};
use tokio::{sync::oneshot, task::JoinHandle};

use crate::{Result, WAIT, diagnostics};

struct LocalProxy {
    addr: SocketAddr,
    endpoint: MtprotoProxy,
    stop: oneshot::Sender<()>,
    task: JoinHandle<std::io::Result<Summary>>,
}
impl LocalProxy {
    async fn open(fake_tls: Option<&str>) -> Result<Self> {
        let secret = Secret::generate()?;
        let cfg = ProxyConfig {
            port: 0,
            pool_size: 0,
            cf: false,
            fake_tls_domain: fake_tls.map(str::to_owned),
            ..ProxyConfig::default()
        };
        let endpoint_secret = secret.password(fake_tls);
        let proxy = Proxy::bind(cfg, secret, Gateway::default()).await?;
        let addr = proxy.address()?;
        let endpoint = MtprotoProxy::new(addr.ip().to_string(), addr.port(), endpoint_secret)?;
        let (stop, shutdown) = oneshot::channel();
        let task = tokio::spawn(proxy.run(async {
            let _ = shutdown.await;
        }));
        Ok(Self {
            addr,
            endpoint,
            stop,
            task,
        })
    }

    async fn close(self) -> Result {
        let _ = self.stop.send(());
        self.task.await??;
        Ok(())
    }
}

struct SmokeAccount {
    id: i64,
    session: TdSession,
    privacy: PrivacyLayer,
}
impl SmokeAccount {
    async fn open(root: &Path, store: &Store, id: i64) -> Result<Self> {
        let session = TdSession::open_account(root, id).await?;
        let tdlib = session
            .tdlib_dir()
            .ok_or("missing account data directory")?
            .to_owned();
        let account = store
            .account(
                id,
                format!("smoke-{id}"),
                tdlib.to_string_lossy().into_owned(),
            )
            .await?;
        let cfg = Privacy {
            keep_deleted: true,
            ghost_read: true,
            ..Privacy::default()
        };
        Ok(Self {
            id,
            session,
            privacy: PrivacyLayer::new(cfg, account, tdlib),
        })
    }

    async fn exercise(&mut self, proxy: Option<&LocalProxy>) -> Result<i32> {
        let (initial, version) = tokio::try_join!(
            self.session.call(Command::GetAuthorizationState, WAIT),
            self.session.call(Command::GetVersion, WAIT),
        )?;
        let native = self.session.id().ok_or("native client did not start")?;
        let Reply::Authorization(AuthState::WaitTdlibParameters) = initial else {
            return Err("unexpected initial TDLib state".into());
        };
        let Reply::Version(version) = version else {
            return Err("missing TDLib version".into());
        };

        // TDLib defers setNetworkType until parameters are available. Submit it
        // first and await both replies. This fixture uses no valid application ID/hash.
        let synthetic = ApiCredentials::new(1, "0".repeat(32))?;
        let (offline, _) = tokio::try_join!(
            biased;
            self.session.call(Command::SetNetworkAvailable(false), WAIT),
            self.session.initialize(synthetic, WAIT),
        )?;
        if !matches!(offline, Reply::Ok) {
            return Err("unexpected network type response".into());
        }
        let tdlib = self.session.tdlib_dir().ok_or("missing TDLib directory")?;
        if !tdlib.join("db.sqlite").is_file() {
            return Err("TDLib did not create its account database".into());
        }

        if let Some(proxy) = proxy {
            let command = Command::AddProxy(proxy.endpoint.clone(), false);
            let Some(Reply::Proxy(added)) =
                self.privacy.call(&self.session, command, 100, WAIT).await?
            else {
                return Err("TDLib did not accept local addProxy".into());
            };
            if added.proxy != proxy.endpoint || added.is_enabled {
                return Err("TDLib returned different proxy parameters".into());
            }
            println!(
                "account={} native_client={native} addProxy accepted {} (disabled)",
                self.id, proxy.addr
            );
        }

        let mut initial_update = false;
        tokio::time::timeout(WAIT, async {
            while let Some(event) = self.session.receive().await? {
                let processed = self
                    .privacy
                    .handle_event(&self.session, event, 100, WAIT)
                    .await?;
                match processed.event {
                    Some(Event::Authorization {
                        authorization_state: AuthState::WaitTdlibParameters,
                    }) => initial_update = true,
                    Some(Event::Authorization {
                        authorization_state: AuthState::WaitPhoneNumber,
                    }) if initial_update => return Ok::<_, Box<dyn Error>>(()),
                    _ => {}
                }
            }
            Err("native authentication updates unavailable".into())
        })
        .await??;

        // The dry run sends no chat traffic. Feed a labelled fixture through
        // the same middleware used to handle native events in a live session.
        self.privacy
            .handle_event(
                &self.session,
                Event::NewMessage {
                    message: fixture(self.id),
                },
                100,
                WAIT,
            )
            .await?;
        let read = Command::ViewMessages {
            chat_id: 10,
            message_ids: vec![123],
            mode: ReadMode::Normal,
        };
        if self
            .privacy
            .call(&self.session, read, 100, WAIT)
            .await?
            .is_some()
        {
            return Err("ghost read was not blocked".into());
        }
        let deleted = self
            .privacy
            .handle_event(
                &self.session,
                Event::DeleteMessages {
                    chat_id: 10,
                    message_ids: vec![123],
                    is_permanent: true,
                    from_cache: false,
                },
                101,
                WAIT,
            )
            .await?;
        let history = self
            .privacy
            .merge_page(10, Vec::new(), None, None, 20)
            .await?;
        if deleted.retained_deletions != 1
            || !matches!(history.as_slice(), [exd_privacy::HistoryEntry::Deleted(row)]
                if row.snapshot.body == format!("dry fixture account {}", self.id))
        {
            return Err("isolated account retention check failed".into());
        }
        println!(
            "account={} native_client={native} version={version} WaitTdlibParameters → WaitPhoneNumber; SQLite fixture retained; ghost read blocked",
            self.id
        );
        Ok(native)
    }
}

pub(crate) async fn run(with_tgws: bool) -> Result {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let _logs = diagnostics(root)?;
    let store = Store::open(root.join("smoke.sqlite3")).await?;

    let mut a = SmokeAccount::open(root, &store, 1).await?;
    let mut b = SmokeAccount::open(root, &store, 2).await?;
    let (dd, ee) = if with_tgws {
        (
            Some(LocalProxy::open(None).await?),
            Some(LocalProxy::open(Some("example.test")).await?),
        )
    } else {
        (None, None)
    };
    let (first, second) = tokio::join!(a.exercise(dd.as_ref()), b.exercise(ee.as_ref()));
    let (closed_a, closed_b) = tokio::join!(a.session.close(), b.session.close());
    if let Some(proxy) = dd {
        proxy.close().await?;
    }
    if let Some(proxy) = ee {
        proxy.close().await?;
    }
    let (first, second) = (first?, second?);
    if first == second {
        return Err("two accounts shared a native ID".into());
    }
    for (expected, closed) in [(first, closed_a?), (second, closed_b?)] {
        let event = closed
            .authorization
            .ok_or("missing native shutdown receipt")?;
        if event["@client_id"] != expected
            || event["authorization_state"]["@type"] != "authorizationStateClosed"
        {
            return Err("shutdown receipt did not match expected client".into());
        }
        println!("client={expected} authorizationStateClosed");
    }
    println!("dry-smoke ok accounts=2 tgws={with_tgws}");
    Ok(())
}

fn fixture(account: i64) -> Message {
    Message {
        id: 123,
        chat_id: 10,
        sender_id: Some(Sender::User { user_id: 17 }),
        topic_id: None,
        reply_to: None,
        date: 100,
        edit_date: 0,
        sending_state: None,
        is_outgoing: false,
        can_be_saved: true,
        forward_info: None,
        has_reply_markup: false,
        self_destruct_type: None,
        content: Content::Text {
            text: FormattedText {
                text: format!("dry fixture account {account}"),
                entities: Vec::new(),
            },
        },
    }
}
