//! exDesktop command-line entry point.
use std::{env, error::Error};

use exd_proto::TdClient;
use tokio::runtime::Handle;

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<(), Box<dyn Error>> {
    if !env::args_os().skip(1).eq(["--check-tdlib"]) {
        return Err("usage: exd-desktop --check-tdlib".into());
    }
    let _logs = exd_core::install_diagnostics(&exd_core::data_dir()?)?;
    let client = TdClient::open(&Handle::current())?;
    let id = client.id();
    let version = exd_proto::probe(client).await?;
    println!(
        "client={id} updateOption(version)={version} authorizationStateWaitTdlibParameters → authorizationStateClosed"
    );
    Ok(())
}
