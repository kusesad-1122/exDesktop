//! Native desktop and headless diagnostic entry points.
mod desktop;
mod fixture;
mod login;
mod media;
mod media_fixture;
mod plugin_fixture;
mod plugin_host;
mod plugins;
mod runtime;
mod smoke;

use std::{env, error::Error, io, path::Path, time::Duration};

use exd_proto::TdRouter;
use exd_ui::{FixtureScene, Mode};

type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;
const WAIT: Duration = Duration::from_secs(10);
const USAGE: &str = "usage: exd-desktop [--check-plugins | --plugin-fixture [--scene plugins|audit|chat|history|streamer] [--screenshot PATH] [--exit-after SECONDS] | --check-media-gpu | --check-gpu | --gpu-bench | --media-fixture [--scene chat|lightbox|streamer] [--screenshot PATH] [--exit-after SECONDS] | --media-bench | --ui-fixture [--scene home|chat|settings|appearance|privacy] [--exit-after SECONDS] | --idle-check | --check-tdlib | --dry-smoke [--with-tgws] | --headless-login [--qr] [--account-id ID]]";

fn diagnostics(root: &Path) -> Result<tracing_appender::non_blocking::WorkerGuard> {
    let logs = exd_core::install_diagnostics(root)?;
    exd_proto::set_log_verbosity(1)?;
    exd_proto::set_log_stream_file(&root.join("logs").join("tdlib.log"), 1024 * 1024)?;
    Ok(logs)
}

fn main() -> Result {
    exd_ui::gpu::mark_startup();
    let mut args = env::args().skip(1);
    let command = args.next();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    match command.as_deref() {
        None => desktop::run(&runtime, Mode::Live, None, FixtureScene::default(), None),
        Some("--ui-fixture") => desktop::fixture(&runtime, args),
        Some("--media-fixture") => desktop::media_fixture(&runtime, args),
        Some("--plugin-fixture") => desktop::plugin_fixture(&runtime, args),
        Some("--media-bench") if args.next().is_none() => desktop::run(
            &runtime,
            Mode::MediaBenchmark,
            None,
            FixtureScene::Media,
            None,
        ),
        Some("--idle-check") => desktop::run(
            &runtime,
            Mode::Live,
            desktop::idle(args)?.or(Some(Duration::from_secs(14))),
            FixtureScene::default(),
            None,
        ),
        Some("--gpu-bench") if args.next().is_none() => desktop::run(
            &runtime,
            Mode::Benchmark,
            None,
            FixtureScene::default(),
            None,
        ),
        _ => runtime.block_on(headless(command.as_deref(), args)),
    }
}

async fn headless(command: Option<&str>, mut args: impl Iterator<Item = String>) -> Result {
    match command {
        Some("--check-plugins") if args.next().is_none() => {
            exd_plugins::check_plugins().await?;
            Ok(())
        }
        Some("--check-media-gpu") if args.next().is_none() => media_fixture::check().await,
        Some("--check-gpu") if args.next().is_none() => {
            exd_ui::gpu::check_gpu().await?;
            Ok(())
        }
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
