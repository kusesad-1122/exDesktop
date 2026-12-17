//! Start the native window on the main thread and give Tokio the account work.
use exd_core::AppConfig;
use exd_ui::{FixtureScene, Mode, Options};
use std::{path::PathBuf, time::Duration};
use tokio::sync::mpsc;

use crate::{Result, diagnostics};

pub(crate) fn idle(mut args: impl Iterator<Item = String>) -> Result<Option<Duration>> {
    match args.next().as_deref() {
        None => Ok(None),
        Some("--exit-after") => {
            let seconds: u64 = args.next().ok_or("expected idle seconds")?.parse()?;
            if !(2..=120).contains(&seconds) || args.next().is_some() {
                return Err("invalid idle interval".into());
            }
            Ok(Some(Duration::from_secs(seconds)))
        }
        _ => Err(crate::USAGE.into()),
    }
}

pub(crate) fn run(
    runtime: &tokio::runtime::Runtime,
    mode: Mode,
    idle_exit: Option<Duration>,
    scene: FixtureScene,
) -> Result {
    let temp = (mode != Mode::Live).then(tempfile::tempdir).transpose()?;
    let root: PathBuf = match &temp {
        Some(temp) => temp.path().to_owned(),
        None => exd_core::data_dir()?,
    };
    if mode == Mode::Live {
        crate::login::reject_workspace_path(&root)?;
    }
    let _logs = diagnostics(&root)?;
    let mut config = AppConfig::load(&root)?;
    if mode != Mode::Live {
        config.settings.privacy.keep_deleted = true;
        config.settings.privacy.collapse_flood = true;
        config.settings.privacy.hide_phone = true;
        config.settings.proxy.enabled = false;
        config.settings.appearance.gpu_blur = mode == Mode::Fixture;
    }
    let (requests, rx) = mpsc::channel(64);
    let (out, updates) = mpsc::channel(128);
    let cfg = config.clone();
    let actor = runtime.spawn(async move {
        let result = match mode {
            Mode::Live => super::runtime::run(root, cfg, rx, out.clone()).await,
            _ => {
                super::fixture::run(&root, cfg, rx, out.clone(), scene == FixtureScene::Chat).await
            }
        };
        if let Err(error) = result {
            eprintln!("desktop actor: {error}");
            let _ = out.try_send(exd_ui::bridge::Update::Status("后台会话已停止".into()));
            let _ = out.try_send(exd_ui::bridge::Update::Stopped);
        }
    });
    let result = exd_ui::run(
        Options {
            config,
            mode,
            idle_exit,
            scene,
        },
        requests,
        updates,
    );
    runtime.block_on(async {
        let _ = tokio::time::timeout(Duration::from_secs(12), actor).await;
    });
    result
}

pub(crate) fn fixture(
    runtime: &tokio::runtime::Runtime,
    mut args: impl Iterator<Item = String>,
) -> Result {
    let first = args.next();
    let (scene, exit) = if first.as_deref() == Some("--scene") {
        let scene = match args.next().as_deref() {
            Some("home") => FixtureScene::Home,
            Some("chat") => FixtureScene::Chat,
            Some("settings") => FixtureScene::Settings,
            Some("appearance") => FixtureScene::Appearance,
            Some("privacy") => FixtureScene::Privacy,
            _ => return Err(crate::USAGE.into()),
        };
        (scene, idle(args)?)
    } else {
        (FixtureScene::Chat, idle(first.into_iter().chain(args))?)
    };
    run(runtime, Mode::Fixture, exit, scene)
}
