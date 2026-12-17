//! Real linked TDLib integration tests. No real account credentials.
use std::{error::Error, time::Duration};

use exd_proto::{ClientError, TdClient, TelegramBackend, Value};
use serde_json::json;
use tokio::{runtime::Handle, time};

type TestResult = Result<(), Box<dyn Error>>;
const WAIT: Duration = Duration::from_secs(8);

async fn announce(client: &mut TdClient) -> Result<String, Box<dyn Error>> {
    let expected = client.id().ok_or("client wasn't initialized")?;
    time::timeout(WAIT, async {
        let mut version = None;
        let mut waiting = false;
        while let Some(event) = client.receive().await {
            assert_eq!(event["@client_id"], expected);
            assert!(
                event.get("@extra").is_none(),
                "correlated reply entered event stream"
            );
            if event["@type"] == "updateOption" && event["name"] == "version" {
                version = event["value"]["value"].as_str().map(str::to_owned);
            }
            if event["authorization_state"]["@type"] == "authorizationStateWaitTdlibParameters" {
                waiting = true;
            }
            if waiting && let Some(version) = version.take() {
                return Ok(version);
            }
        }
        Err("TDLib event stream closed".into())
    })
    .await?
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_client_lifecycle() -> TestResult {
    let runtime = Handle::current();
    let mut first = TdClient::open(&runtime)?;
    let mut second = TdClient::open(&runtime)?;
    assert_eq!(first.id(), None);
    assert_eq!(second.id(), None);
    assert!(matches!(
        first.send(&Value::Null),
        Err(ClientError::InvalidRequest)
    ));

    exd_proto::set_log_verbosity(1)?;
    let (a, b, version, revision) = tokio::join!(
        first.call(json!({"@type":"testSquareInt","x":13}), WAIT),
        second.call(json!({"@type":"testSquareInt","x":19}), WAIT),
        first.call(json!({"@type":"getOption","name":"version"}), WAIT),
        second.call(json!({"@type":"getOption","name":"commit_hash"}), WAIT),
    );
    let (a, b, version, revision) = (a?, b?, version?, revision?);
    let id1 = first.id().ok_or("missing first native ID")?;
    let id2 = second.id().ok_or("missing second native ID")?;
    assert_ne!(id1, id2);
    assert_eq!(a["@client_id"], id1);
    assert_eq!(b["@client_id"], id2);
    assert_eq!(version["@client_id"], id1);
    assert_eq!(revision["@client_id"], id2);
    assert_ne!(a["@extra"], b["@extra"]);
    assert_ne!(a["@extra"], version["@extra"]);
    assert_eq!(a["value"], 169);
    assert_eq!(b["value"], 361);
    let (v1, v2) = tokio::try_join!(announce(&mut first), announce(&mut second))?;
    assert_eq!(v1, v2);
    assert_eq!(version["value"], v1);
    let expected = include_str!("../../../scripts/tdlib.rev").trim();
    assert_eq!(revision["value"], expected);
    println!(
        "concurrent clients={id1},{id2} correlated {:?}, {:?} results=169,361 version={v1} TDLib commit_hash={expected}",
        a["@extra"], b["@extra"]
    );

    let (a, b) = tokio::join!(first.close(), second.close());
    for (id, result) in [(id1, a), (id2, b)] {
        let event = result?
            .authorization
            .ok_or("missing authorizationStateClosed")?;
        assert_eq!(event["@client_id"], id);
        assert_eq!(
            event["authorization_state"]["@type"],
            "authorizationStateClosed"
        );
        println!("client={id} authorizationStateWaitTdlibParameters → authorizationStateClosed");
    }
    let unused = TdClient::open(&runtime)?;
    assert_eq!(unused.id(), None);
    assert!(unused.close().await?.authorization.is_none());
    drop(TdClient::open(&runtime)?);
    println!("unused handles allocated no TDLib client");
    Ok(())
}

#[tokio::test]
async fn expired_and_cancelled_calls_do_not_pollute_updates() -> TestResult {
    let mut client = TdClient::open(&Handle::current())?;
    let slow = json!({"@type":"setAlarm","seconds":0.08});
    assert!(matches!(
        client.call(slow.clone(), Duration::from_millis(2)).await,
        Err(ClientError::CallTimeout)
    ));
    {
        let abandoned = client.call(slow, WAIT);
        tokio::pin!(abandoned);
        tokio::select! {
            _ = &mut abandoned => return Err("alarm finished before cancellation".into()),
            _ = time::sleep(Duration::from_millis(5)) => {}
        }
    }
    announce(&mut client).await?;
    time::sleep(Duration::from_millis(100)).await;
    let confirmation = client
        .call(json!({"@type":"testSquareInt","x":23}), WAIT)
        .await?;
    assert_eq!(confirmation["value"], 529);
    while let Ok(event) = time::timeout(Duration::from_millis(20), client.receive()).await {
        let Some(event) = event else { break };
        assert!(event.get("@extra").is_none());
    }
    assert!(client.close().await?.authorization.is_some());
    println!("timeout and cancellation discarded native alarm responses");
    Ok(())
}

#[tokio::test]
async fn flooded_account_does_not_block_other_account() -> TestResult {
    let runtime = Handle::current();
    let stalled = TdClient::open(&runtime)?;
    let live = TdClient::open(&runtime)?;
    for n in 1..=320 {
        match stalled.send(&json!({"@type":"testSquareInt","x":n})) {
            Ok(()) => {}
            Err(ClientError::Stopped) => break,
            Err(e) => return Err(e.into()),
        }
    }
    let response = live
        .call(json!({"@type":"testSquareInt","x":17}), WAIT)
        .await?;
    assert_eq!(response["value"], 289);
    time::sleep(Duration::from_millis(80)).await;
    assert!(matches!(
        stalled.close().await,
        Err(ClientError::EventOverflow)
    ));
    assert!(live.close().await?.authorization.is_some());
    println!("full account inbox closed only its own slot");
    Ok(())
}

#[tokio::test]
async fn typed_directory_lease_and_nonblocking_update_consumer() -> TestResult {
    use exd_proto::{AuthState, Command, Event, Reply, TdSession};
    let root = tempfile::tempdir()?;
    let mut session = TdSession::open_account(root.path(), 29).await?;
    assert!(
        session
            .tdlib_dir()
            .is_some_and(|p| p.ends_with("accounts/29/tdlib"))
    );
    assert!(matches!(
        TdSession::open_account(root.path(), 29).await,
        Err(ClientError::AccountInUse)
    ));
    let requests = session.requests();
    let (response, update) = tokio::join!(
        requests.call(Command::GetVersion, WAIT),
        time::timeout(WAIT, async {
            while let Some(event) = session.receive().await? {
                if let Event::Authorization {
                    authorization_state,
                } = event
                {
                    return Ok::<_, ClientError>(authorization_state);
                }
            }
            Err(ClientError::Stopped)
        })
    );
    assert!(matches!(response?, Reply::Version(_)));
    assert_eq!(update??, AuthState::WaitTdlibParameters);
    assert!(session.close().await?.authorization.is_some());
    assert!(matches!(
        requests.call(Command::GetVersion, WAIT).await,
        Err(ClientError::Stopped)
    ));
    let unused = TdSession::open_account(root.path(), 29).await?;
    assert!(unused.close().await?.authorization.is_none());
    println!("account lease and concurrent typed request/update consumer verified");
    Ok(())
}
