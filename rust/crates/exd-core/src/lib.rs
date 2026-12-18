//! Isolated application data, portable settings and diagnostics.
mod config;
mod diagnostics;

pub use config::{
    AppConfig, Appearance, ConfigError, Credentials, Messages, PluginSecurityLevel, PluginsConfig,
    Privacy, ProxyConfig, Settings, SettingsPreset,
};
pub use diagnostics::install_diagnostics;
use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

/// Resolve the Rust client's private directory, never migrating C++ tdata.
///
/// # Errors
/// Rejects empty overrides, the legacy application directory and missing OS paths.
pub fn data_dir() -> io::Result<PathBuf> {
    let path = match env::var_os("EXD_DATA_DIR") {
        Some(path) => PathBuf::from(path),
        None => dirs::data_dir()
            .ok_or_else(|| io::Error::other("missing application data root"))?
            .join("exDesktop-rs"),
    };
    if path.as_os_str().is_empty()
        || legacy(&path)
        || path
            .ancestors()
            .find_map(|p| p.canonicalize().ok())
            .is_some_and(|p| legacy(&p))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "choose a separate exDesktop-rs directory",
        ));
    }
    Ok(path)
}

fn legacy(path: &Path) -> bool {
    if path
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("exDesktop"))
    {
        return true;
    }
    dirs::data_dir().is_some_and(|root| {
        path.strip_prefix(root).is_ok_and(|relative| {
            relative
                .components()
                .next()
                .is_some_and(|c| c.as_os_str().eq_ignore_ascii_case("exDesktop"))
        })
    })
}

fn private_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(path)
}
