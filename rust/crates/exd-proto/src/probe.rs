//! Credential-free lifecycle check for the native library.
use std::time::Duration;

use serde_json::json;
use thiserror::Error;
use tokio::time;

use crate::{ClientError, CloseReport, TelegramBackend};

/// Failures during the pre-authentication handshake.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ProbeError {
    /// Request submission or shutdown failed.
    #[error(transparent)]
    Client(#[from] ClientError),
    /// The required events did not arrive within the startup deadline.
    #[error("timed out waiting for TDLib startup events")]
    Timeout(#[from] time::error::Elapsed),
    /// Version query and unsolicited option update must agree.
    #[error("missing or inconsistent TDLib version")]
    Version,
}

/// Version and actual shutdown receipt from a credential-free probe.
#[derive(Debug)]
pub struct ProbeReport {
    /// Native library version confirmed by both update and response.
    pub version: String,
    /// Actual native shutdown receipt.
    pub closed: CloseReport,
}

/// Request the library version, verify initial events and await full shutdown.
pub async fn probe(client: impl TelegramBackend) -> Result<String, ProbeError> {
    Ok(probe_report(client).await?.version)
}

/// Run the pre-authentication probe and preserve the native closure update.
pub async fn probe_report(mut client: impl TelegramBackend) -> Result<ProbeReport, ProbeError> {
    let result = time::timeout(Duration::from_secs(10), startup(&mut client)).await;
    let closed = client.close().await?;
    Ok(ProbeReport {
        version: result??,
        closed,
    })
}

async fn startup(client: &mut impl TelegramBackend) -> Result<String, ProbeError> {
    const TAG: &str = "exd.version";
    client.send(&json!({"@type":"getOption", "name":"version", "@extra":TAG}))?;
    let mut version = None;
    let mut reply = None;
    let mut waiting = false;
    while let Some(event) = client.receive().await {
        match event["@type"].as_str() {
            Some("updateOption") if event["name"] == "version" => {
                version = event["value"]["value"].as_str().map(str::to_owned);
            }
            Some("updateAuthorizationState") => {
                waiting = event["authorization_state"]["@type"]
                    == "authorizationStateWaitTdlibParameters";
            }
            Some("optionValueString") if event["@extra"] == TAG => {
                reply = event["value"].as_str().map(str::to_owned);
            }
            Some("error") if event["@extra"] == TAG => return Err(ProbeError::Version),
            _ => {}
        }
        if let (true, Some(value), Some(response)) = (waiting, &version, &reply) {
            if value.is_empty() || value != response {
                return Err(ProbeError::Version);
            }
            return Ok(value.to_owned());
        }
    }
    Err(ClientError::Stopped.into())
}
