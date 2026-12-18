//! Configure development TDLib lookup and optional compile-time Telegram API credentials.
use std::env;

fn main() -> Result<(), env::VarError> {
    for var in [
        "TG_API_ID",
        "TG_API_HASH",
        "TDESKTOP_API_ID",
        "TDESKTOP_API_HASH",
    ] {
        println!("cargo::rerun-if-env-changed={var}");
    }
    if env::var("CARGO_CFG_TARGET_OS")? == "macos" {
        let lib = env::var("DEP_TDJSON_LIBDIR")?;
        println!("cargo::rustc-link-arg=-Wl,-rpath,{lib}");
    }
    Ok(())
}
