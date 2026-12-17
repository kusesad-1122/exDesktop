//! Locate the development TDLib build when launching outside Cargo.
use std::env;

fn main() -> Result<(), env::VarError> {
    if env::var("CARGO_CFG_TARGET_OS")? == "macos" {
        let lib = env::var("DEP_TDJSON_LIBDIR")?;
        println!("cargo::rustc-link-arg=-Wl,-rpath,{lib}");
    }
    Ok(())
}
