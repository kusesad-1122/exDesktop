//! Native exDesktop window, account bridge and GPU diagnostics.
pub mod bridge;
pub mod gpu;

mod bench;
mod fonts;
mod media;
mod qr;
mod rich;
mod state;
mod theme;
mod view;
mod virtual_list;
mod wheel;

use std::{path::PathBuf, sync::Mutex, time::Duration};

use exd_core::AppConfig;
use iced::{Element, Size, Task, Theme, window};
use tokio::sync::mpsc;

use bridge::{Request, Update};
use state::{Msg, State};

type View<'a> = Element<'a, Msg, Theme, gpu::Renderer>;

/// Which UI entry point to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Production form and native sessions.
    Live,
    /// Explicitly labelled local fixture.
    Fixture,
    /// Programmatically scroll the fixture using the real window compositor.
    Benchmark,
    /// Browse the media fixture, then measure background memory and CPU.
    MediaBenchmark,
}

/// Initial surface for a local fixture capture.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum FixtureScene {
    /// Open the virtualized chat for resource measurements.
    #[default]
    Chat,
    /// Show the dashboard with no chat selected.
    Home,
    /// Present the settings index over the dashboard.
    Settings,
    /// Present the appearance controls over the dashboard.
    Appearance,
    /// Present the privacy controls over the dashboard.
    Privacy,
    /// Open the mixed local media chat.
    Media,
    /// Open the media chat with a high-resolution photo lightbox.
    MediaLightbox,
    /// Open the media chat with streamer-mode masking enabled.
    MediaStreamer,
    /// Present the installed plugin catalog over the dashboard.
    Plugins,
    /// Present the activity journal.
    PluginAudit,
    /// Show the results of real plugin hooks in a local chat fixture.
    PluginChat,
    /// Load a virtualized 10,000-message chat with both built-in plugins active.
    PluginHistory,
    /// Show the same local plugin conversation with streamer masking enabled.
    PluginStreamer,
}

impl FixtureScene {
    /// Whether this scene uses the mixed media fixture actor.
    pub fn is_media(self) -> bool {
        matches!(
            self,
            Self::Media | Self::MediaLightbox | Self::MediaStreamer
        )
    }

    /// Whether this scene uses the explicit plugin fixture actor.
    pub fn is_plugin(self) -> bool {
        matches!(
            self,
            Self::Plugins
                | Self::PluginAudit
                | Self::PluginChat
                | Self::PluginHistory
                | Self::PluginStreamer
        )
    }
}

/// Immutable launch options.
pub struct Options {
    /// Desktop configuration from isolated storage.
    pub config: AppConfig,
    /// Whether to use live or diagnostic data.
    pub mode: Mode,
    /// Close after a diagnostic idle interval.
    pub idle_exit: Option<Duration>,
    /// Optional initial surface in the fixture window.
    pub scene: FixtureScene,
    /// Optional path for a diagnostic screenshot of the real window framebuffer.
    pub screenshot: Option<PathBuf>,
}

/// Run the native window on the calling thread.
pub fn run(
    options: Options,
    send: mpsc::Sender<Request>,
    updates: mpsc::Receiver<Update>,
) -> Result<(), Box<dyn std::error::Error>> {
    let faces = fonts::install();
    let mode = options.mode;
    let state = Mutex::new(Some(State::new(options, send, faces)));
    let events = Mutex::new(Some(updates));
    let app = iced::application(
        move || {
            let state = state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
                .expect("window starts once");
            let rx = events
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
                .expect("event receiver starts once");
            let stream = iced::futures::stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|event| (event, rx))
            });
            (state, Task::run(stream, Msg::Backend))
        },
        State::update,
        State::view,
    )
    .title(match mode {
        Mode::Live => "exDesktop",
        Mode::Fixture => "exDesktop · 本地测试数据",
        Mode::Benchmark => "exDesktop · Metal 滚动验证",
        Mode::MediaBenchmark => "exDesktop · 媒体压测",
    })
    .executor::<UiExecutor>()
    .default_font(faces.sans)
    .theme(|state: &State| state.palette().iced())
    .subscription(State::subscribe)
    .window(window::Settings {
        size: Size::new(1280., 820.),
        min_size: Some(Size::new(780., 560.)),
        exit_on_close_request: false,
        position: window::Position::Centered,
        ..Default::default()
    });
    app.run()?;
    if mode != Mode::Benchmark
        && let Some(info) = gpu::frame_info()
    {
        let frames = gpu::take_metrics();
        let end = info.at;
        let idle_frames = frames
            .iter()
            .filter(|frame| end.saturating_duration_since(frame.at) <= Duration::from_secs(8))
            .count();
        println!(
            "window_last size={}x{} scale={:.2} presents={} validation_errors={}",
            info.width, info.height, info.scale, idle_frames, info.errors
        );
    }
    if mode == Mode::Benchmark {
        bench::result()?;
    }
    Ok(())
}

struct UiExecutor(tokio::runtime::Runtime);

impl iced::Executor for UiExecutor {
    fn new() -> std::io::Result<Self> {
        Ok(Self(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()?,
        ))
    }
    fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
        self.0.spawn(task);
    }
    fn block_on<T>(&self, task: impl Future<Output = T>) -> T {
        self.0.block_on(task)
    }
    fn enter<T>(&self, f: impl FnOnce() -> T) -> T {
        let _guard = self.0.enter();
        f()
    }
}
