//! Disk and process-level configuration tests.
use exd_core::{AppConfig, ConfigError, SettingsPreset};
use std::{env, fs, process::Command};

type Result = std::result::Result<(), Box<dyn std::error::Error>>;

#[test]
fn recovery_and_forward_compatibility() -> Result {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let mut config = AppConfig::load(dir)?;
    config.credentials.proxy_secret = Some("local-only".into());
    config.save(dir)?;
    config.settings.media_cache_mib = 32;
    config.save(dir)?;
    assert_eq!(AppConfig::load(dir)?, config);
    let path = dir.join("config.json");
    fs::write(&path, b"{")?;
    let old = AppConfig::load(dir)?;
    assert_eq!(old.settings.media_cache_mib, 64);
    config.save(dir)?;
    fs::remove_file(&path)?;
    assert_eq!(AppConfig::load(dir)?, old);
    fs::write(&path, r#"{"schema_version":999}"#)?;
    assert!(matches!(
        AppConfig::load(dir),
        Err(ConfigError::Version(999))
    ));
    assert!(config.save(dir).is_err());
    assert_eq!(fs::read_dir(dir)?.count(), 2);
    Ok(())
}

#[test]
fn preset_allowlist() -> Result {
    let mut config = AppConfig::default();
    config.credentials.api_key = Some("private-one".into());
    config.credentials.proxy_secret = Some("private-two".into());
    config.credentials.telegram_api_id = Some(424_242);
    config.credentials.telegram_api_hash = Some("0123456789abcdef0123456789abcdef".into());
    let data = SettingsPreset::capture("work".into(), &config).export()?;
    assert!(
        !data.contains("private-")
            && !data.contains("credentials")
            && !data.contains("424242")
            && !data.contains("0123456789abcdef")
    );
    let preset = SettingsPreset::import(
        r#"{"v":0,"name":"mobile","settings":{"media_cache_mib":16,"proxy":{"secret":"bad"}}}"#,
    )?;
    assert!(!preset.export()?.contains("bad"));
    preset.apply(&mut config)?;
    assert_eq!(config.settings.media_cache_mib, 16);
    assert_eq!(config.credentials.api_key.as_deref(), Some("private-one"));
    assert_eq!(config.credentials.telegram_api_id, Some(424_242));
    assert_eq!(
        config.credentials.telegram_api_hash.as_deref(),
        Some("0123456789abcdef0123456789abcdef")
    );
    assert!(SettingsPreset::import(r#"{"v":2,"name":"x","settings":{}}"#).is_err());
    Ok(())
}

#[test]
fn isolated_panic_and_log() -> Result {
    if env::var_os("EXD_TEST_PANIC_CHILD").is_some() {
        let dir = exd_core::data_dir()?;
        let guard = exd_core::install_diagnostics(&dir)?;
        tracing::warn!("log-example token=PRIVATE123 +86 138-1234-5678");
        drop(guard);
        panic!(
            "crash-example authorization: Bearer PRIVATE123 api_key=PRIVATE456 +86 138-1234-5678"
        );
    }
    let temp = tempfile::tempdir()?;
    let output = Command::new(env::current_exe()?)
        .args(["--exact", "isolated_panic_and_log", "--nocapture"])
        .env("EXD_TEST_PANIC_CHILD", "1")
        .env("EXD_DATA_DIR", temp.path())
        .output()?;
    assert!(!output.status.success());
    for (sub, expected) in [("logs", "log-example"), ("crash-reports", "crash-example")] {
        let file = fs::read_dir(temp.path().join(sub))?
            .next()
            .expect("diagnostic file")?
            .path();
        let content = fs::read_to_string(file)?;
        assert!(content.contains(expected) && content.contains("[redacted]"));
        assert!(!content.contains("PRIVATE") && !content.contains("5678"));
        if sub == "logs" {
            assert!(content.lines().all(|line| {
                line.split_once(' ')
                    .is_some_and(|(time, _)| time.get(10..11) == Some("T") && time.ends_with('Z'))
            }));
        } else {
            let time = content.lines().nth(1).expect("crash timestamp");
            assert!(
                time.strip_prefix("Time (unix ns) ")
                    .unwrap_or("")
                    .parse::<u128>()
                    .is_ok()
            );
        }
    }
    Ok(())
}

#[test]
fn paths_respect_override_and_legacy_boundary() -> Result {
    if let Some(case) = env::var_os("EXD_PATH_TEST") {
        if case == "legacy" {
            assert!(exd_core::data_dir().is_err());
        } else if case == "default" {
            let dir = exd_core::data_dir()?;
            assert!(dir.ends_with("exDesktop-rs"));
            #[cfg(target_os = "macos")]
            assert!(dir.ends_with("Library/Application Support/exDesktop-rs"));
        } else {
            assert_eq!(exd_core::data_dir()?, std::path::PathBuf::from(case));
        }
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    for case in ["default", "legacy", "custom"] {
        let mut command = Command::new(env::current_exe()?);
        command
            .args(["--exact", "paths_respect_override_and_legacy_boundary"])
            .env_remove("EXD_DATA_DIR");
        match case {
            "legacy" => {
                command
                    .env("EXD_PATH_TEST", case)
                    .env("EXD_DATA_DIR", dir.path().join("exDesktop"));
            }
            "default" => {
                command.env("EXD_PATH_TEST", case);
            }
            _ => {
                command
                    .env("EXD_PATH_TEST", dir.path())
                    .env("EXD_DATA_DIR", dir.path());
            }
        }
        assert!(command.output()?.status.success(), "path case {case}");
    }
    Ok(())
}
