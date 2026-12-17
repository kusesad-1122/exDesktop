//! File diagnostics; no unfiltered panic hook is chained.
use regex::Regex;
use std::{
    backtrace::Backtrace,
    io::{self, Write},
    path::Path,
    sync::LazyLock,
    time::{SystemTime, UNIX_EPOCH},
};
use tracing_appender::{
    non_blocking::{NonBlocking, WorkerGuard},
    rolling::{RollingFileAppender, Rotation},
};

static PRIVATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?ix)
(?:[\w-]*(?:token|secret|password|api[_-]?(?:key|id|hash)|session|_key|authorization|bearer)[\w-]*["']?\s*(?:[:=]\s*)?(?:bearer\s+)?(?:"[^"\n]*"|'[^'\n]*'|[^\s,;]+))
|(?:\d{5,12}:[\w-]{20,})
|(?:\+?\d(?:[ ().-]*\d){7,14})
|(?:[a-f0-9]{32,}|(?:sk-|gh[pousr]_|github_pat_)[\w-]{8,}|eyJ[\w.-]{15,})
|(?:(?:/Users/|/home/|[A-Z]:\\Users\\)[^/\\\s]+)
"#).expect("static redaction expression must compile")
});
static LOG_TIMESTAMP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d{1,9})?Z ")
        .expect("static timestamp expression must compile")
});
fn scrub(input: &str) -> String {
    PRIVATE.replace_all(input, "[redacted]").into_owned()
}

struct Filtered(NonBlocking);
impl Write for Filtered {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let line = String::from_utf8_lossy(data);
        let end = LOG_TIMESTAMP
            .find(&line)
            .map_or(0, |timestamp| timestamp.end());
        let mut filtered = line[..end].to_owned();
        filtered.push_str(&scrub(&line[end..]));
        self.0.write_all(filtered.as_bytes())?;
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// Install daily tracing logs and a synchronous panic report writer once per process.
/// Keep the guard alive until shutdown so the logging thread can drain its queue.
///
/// # Errors
/// Returns an error for unwritable directories or a previously installed subscriber.
pub fn install_diagnostics(dir: &Path) -> io::Result<WorkerGuard> {
    let logs = dir.join("logs");
    let reports = dir.join("crash-reports");
    super::private_dir(&logs)?;
    super::private_dir(&reports)?;
    LazyLock::force(&PRIVATE);
    let appender = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix("exd")
        .filename_suffix("log")
        .max_log_files(7)
        .build(logs)
        .map_err(io::Error::other)?;
    let (writer, guard) = tracing_appender::non_blocking::NonBlockingBuilder::default()
        .buffered_lines_limit(1024)
        .finish(appender);
    tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(move || Filtered(writer.clone()))
        .try_init()
        .map_err(|e| io::Error::other(e.to_string()))?;
    std::panic::set_hook(Box::new(move |info| {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let detail = scrub(&format!("{info}\n{}", Backtrace::force_capture()));
        let body = format!(
            "exDesktop-rs {} {}\nTime (unix ns) {now}\n{detail}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
        );
        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        if let Ok(mut output) =
            options.open(reports.join(format!("crash-{now}-{}.txt", std::process::id())))
        {
            let _ = output
                .write_all(body.as_bytes())
                .and_then(|()| output.sync_all());
        }
    }));
    tracing::info!("diagnostics installed");
    Ok(guard)
}
