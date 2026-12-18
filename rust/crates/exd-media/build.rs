//! Link the native media bridge to the macOS SDK.
fn main() {
    println!("cargo:rerun-if-changed=native/macos.m");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    cc::Build::new()
        .file("native/macos.m")
        .flag("-fobjc-arc")
        .compile("exd_native_media");
    for framework in [
        "Foundation",
        "AVFoundation",
        "VideoToolbox",
        "CoreVideo",
        "CoreMedia",
        "AudioToolbox",
        "CoreAudio",
        "Metal",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}
