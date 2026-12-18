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
    screenshot: Option<PathBuf>,
) -> Result {
    let temp = (mode != Mode::Live).then(tempfile::tempdir).transpose()?;
    let root: PathBuf = match &temp {
        Some(temp) => std::env::var_os("EXD_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| temp.path().to_owned()),
        None => exd_core::data_dir()?,
    };
    if mode == Mode::Live {
        crate::login::reject_workspace_path(&root)?;
    }
    let _logs = diagnostics(&root)?;
    let mut config = AppConfig::load(&root)?;
    if mode != Mode::Live {
        config.settings.privacy.keep_deleted = true;
        config.settings.privacy.collapse_flood = !scene.is_media() && mode != Mode::MediaBenchmark;
        config.settings.privacy.hide_phone = true;
        config.settings.proxy.enabled = false;
        config.settings.appearance.gpu_blur = mode == Mode::Fixture;
        if matches!(mode, Mode::Benchmark | Mode::MediaBenchmark) {
            config.settings.plugins.enabled = false;
        }
        if scene.is_plugin() {
            config.settings.plugins.enabled = true;
            config.settings.privacy.streamer_mode = scene == FixtureScene::PluginStreamer;
        }
        if scene.is_media() || mode == Mode::MediaBenchmark {
            config.settings.appearance.gpu_blur = true;
            config.settings.privacy.streamer_mode = scene == FixtureScene::MediaStreamer;
            config.settings.privacy.keyword_radar = false;
            config.settings.media_cache_mib = config.settings.media_cache_mib.max(64);
        }
    }
    let (requests, rx) = mpsc::channel(256);
    let (out, updates) = mpsc::channel(512);
    let cfg = config.clone();
    let actor = runtime.spawn(async move {
        let result = match mode {
            Mode::Live => super::runtime::run(root, cfg, rx, out.clone()).await,
            Mode::MediaBenchmark => super::fixture::run_media(&root, cfg, rx, out.clone()).await,
            _ if scene.is_media() => super::fixture::run_media(&root, cfg, rx, out.clone()).await,
            _ if scene.is_plugin() => {
                super::plugin_fixture::run(&root, cfg, rx, out.clone(), scene).await
            }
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
            screenshot,
        },
        requests,
        updates,
    );
    runtime.block_on(async {
        let _ = tokio::time::timeout(Duration::from_secs(15), actor).await;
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
    run(runtime, Mode::Fixture, exit, scene, None)
}

pub(crate) fn media_fixture(
    runtime: &tokio::runtime::Runtime,
    mut args: impl Iterator<Item = String>,
) -> Result {
    let mut scene = FixtureScene::Media;
    let mut exit = None;
    let mut screenshot = None;
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--scene" => {
                scene = match args.next().as_deref() {
                    Some("chat") | None => FixtureScene::Media,
                    Some("lightbox") => FixtureScene::MediaLightbox,
                    Some("streamer") => FixtureScene::MediaStreamer,
                    _ => return Err(crate::USAGE.into()),
                };
            }
            "--exit-after" => {
                let seconds: u64 = args.next().ok_or("expected idle seconds")?.parse()?;
                if !(2..=120).contains(&seconds) || exit.is_some() {
                    return Err(crate::USAGE.into());
                }
                exit = Some(Duration::from_secs(seconds));
            }
            "--screenshot" => {
                if screenshot.is_some() {
                    return Err(crate::USAGE.into());
                }
                screenshot = Some(PathBuf::from(
                    args.next().ok_or("expected screenshot path")?,
                ));
            }
            _ => return Err(crate::USAGE.into()),
        }
    }
    run(runtime, Mode::Fixture, exit, scene, screenshot)
}

pub(crate) fn plugin_fixture(
    runtime: &tokio::runtime::Runtime,
    mut args: impl Iterator<Item = String>,
) -> Result {
    let mut scene = FixtureScene::Plugins;
    let mut exit = None;
    let mut screenshot = None;
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--scene" => {
                scene = match args.next().as_deref() {
                    Some("plugins") => FixtureScene::Plugins,
                    Some("audit") => FixtureScene::PluginAudit,
                    Some("chat") => FixtureScene::PluginChat,
                    Some("history") => FixtureScene::PluginHistory,
                    Some("streamer") => FixtureScene::PluginStreamer,
                    _ => return Err(crate::USAGE.into()),
                };
            }
            "--exit-after" => {
                let seconds: u64 = args.next().ok_or("expected idle seconds")?.parse()?;
                if !(2..=120).contains(&seconds) || exit.is_some() {
                    return Err(crate::USAGE.into());
                }
                exit = Some(Duration::from_secs(seconds));
            }
            "--screenshot" => {
                if screenshot.is_some() {
                    return Err(crate::USAGE.into());
                }
                screenshot = Some(PathBuf::from(
                    args.next().ok_or("expected screenshot path")?,
                ));
            }
            _ => return Err(crate::USAGE.into()),
        }
    }
    run(runtime, Mode::Fixture, exit, scene, screenshot)
}
