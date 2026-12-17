//! Integration tests against the linked TDLib. No credentials or database required.
use std::{error::Error, time::Duration};

use exd_proto::{ClientError, TdClient, TelegramBackend, Value};
use serde_json::json;
use tokio::{runtime::Handle, time};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_client_lifecycle() -> Result<(), Box<dyn Error>> {
    let runtime = Handle::current();
    let mut previous = None;
    for _ in 0..2 {
        let client = TdClient::open(&runtime)?;
        let id = client.id();
        assert_ne!(previous, Some(id), "expected a new native client id");
        assert!(
            matches!(TdClient::open(&runtime), Err(ClientError::Busy)),
            "concurrent receivers must be rejected"
        );
        assert!(
            matches!(client.send(&Value::Null), Err(ClientError::InvalidRequest)),
            "reject invalid requests before calling TDLib"
        );
        let version = exd_proto::probe(client).await?;
        println!(
            "client={id} updateOption(version)={version} matched getOption, authorizationStateWaitTdlibParameters → authorizationStateClosed"
        );
        previous = Some(id);
    }

    // An abandoned handle must still let the next client acquire the stream.
    drop(TdClient::open(&runtime)?);
    let next = time::timeout(Duration::from_secs(12), async {
        loop {
            match TdClient::open(&runtime) {
                Err(ClientError::Busy) => time::sleep(Duration::from_millis(20)).await,
                result => return result,
            }
        }
    })
    .await??;
    next.close().await?;
    println!("dropped handle released the receiver, close before login passed");

    // Check the running library's provenance independently of its filename.
    let mut client = TdClient::open(&runtime)?;
    client.send(&json!({"@type":"getOption","name":"commit_hash","@extra":"revision"}))?;
    let revision = time::timeout(Duration::from_secs(10), async {
        while let Some(event) = client.receive().await {
            if event["@extra"] == "revision" {
                return event["value"].as_str().map(str::to_owned);
            }
        }
        None
    })
    .await?;
    // Shutdown must also work with more pending responses than queue slots.
    for _ in 0..128 {
        client.send(&json!({"@type":"getOption","name":"version"}))?;
    }
    time::timeout(Duration::from_secs(12), client.close()).await??;
    let expected = include_str!("../../../scripts/tdlib.rev").trim();
    assert_eq!(revision.as_deref(), Some(expected), "wrong TDLib revision");
    println!("TDLib commit_hash={expected}, shutdown with pending requests passed");
    Ok(())
}
