//! Generate only the TDLib entry points used by the safe client.
use std::{env, error::Error, path::PathBuf};

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-env-changed=TDJSON_DIR");
    let root = match env::var_os("TDJSON_DIR") {
        Some(path) => PathBuf::from(path),
        None => {
            let arch = match env::var("CARGO_CFG_TARGET_ARCH")?.as_str() {
                "aarch64" => "arm64".to_owned(),
                other => other.to_owned(),
            };
            PathBuf::from(env::var("CARGO_MANIFEST_DIR")?)
                .join("../../vendor/tdlib")
                .join(arch)
        }
    };
    let include = root.join("include");
    let header = include.join("td/telegram/td_json_client.h");
    if !header.exists() {
        return Err(
            "missing TDLib headers, run rust/scripts/build_tdlib.sh or set TDJSON_DIR".into(),
        );
    }
    let lib = root.join("lib").canonicalize()?;
    println!("cargo::rustc-link-search=native={}", lib.display());
    println!("cargo::rustc-link-lib=dylib=tdjson");
    println!("cargo::metadata=libdir={}", lib.display());
    if env::var("CARGO_CFG_TARGET_OS")? == "macos" {
        let dylib = lib.join("libtdjson.dylib");
        if !dylib.is_file() {
            return Err("missing libtdjson.dylib, run rust/scripts/build_tdlib.sh".into());
        }
        println!("cargo::rerun-if-changed={}", dylib.display());
        println!("cargo::rustc-link-arg=-Wl,-rpath,{}", lib.display());
    }
    let bindings = bindgen::Builder::default()
        .header(header.to_string_lossy())
        .clang_arg(format!("-I{}", include.display()))
        .allowlist_function("td_(create_client_id|send|receive|execute)")
        .parse_callbacks(Box::new(bindgen::CargoCallbacks::new()))
        .generate()?;
    bindings.write_to_file(PathBuf::from(env::var("OUT_DIR")?).join("tdjson.rs"))?;
    Ok(())
}
