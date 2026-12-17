//! exDesktop headless command-line entry point.
mod login;
mod smoke;

use std::{env, error::Error, io, path::Path, time::Duration};

use exd_proto::TdRouter;

type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;
const WAIT: Duration = Duration::from_secs(10);
const USAGE: &str = "usage: exd-desktop --check-tdlib | --dry-smoke [--with-tgws] | --headless-login [--qr] [--account-id ID]";

fn diagnostics(root: &Path) -> Result<tracing_appender::non_blocking::WorkerGuard> {
    let logs = exd_core::install_diagnostics(root)?;
    exd_proto::set_log_verbosity(1)?;
    exd_proto::set_log_stream_file(&root.join("logs").join("tdlib.log"), 1024 * 1024)?;
    Ok(logs)
}

#[tokio::main(worker_threads = 2)]
async fn main() -> Result {
    let mut args = env::args().skip(1);
    match args.next().as_deref() {
        Some("--check-tdlib") if args.next().is_none() => check().await,
        Some("--dry-smoke") => match (args.next().as_deref(), args.next()) {
            (None, None) => smoke::run(false).await,
            (Some("--with-tgws"), None) => smoke::run(true).await,
            _ => Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE).into()),
        },
        Some("--headless-login") => login::run(args).await,
        Some("--help" | "-h") => {
            println!("{USAGE}");
            Ok(())
        }
        _ => Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE).into()),
    }
}

async fn check() -> Result {
    let _logs = diagnostics(&exd_core::data_dir()?)?;
    let report = exd_proto::probe_report(TdRouter::global()?.open()).await?;
    let closed = report
        .closed
        .authorization
        .ok_or("missing TDLib shutdown update")?;
    println!(
        "client={} updateOption(version)={} authorizationStateWaitTdlibParameters → authorizationStateClosed",
        closed["@client_id"], report.version
    );
    Ok(())
}
