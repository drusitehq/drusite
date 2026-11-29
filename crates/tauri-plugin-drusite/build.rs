// SPDX-License-Identifier: AGPL-3.0-or-later

fn main() {
    // ScreenCaptureKit's Swift bridge (the computer's sound, on macOS) loads the Swift runtime
    // through @rpath; it's in the system, where nothing points by default.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    }
    // No commands for the webview: the app calls this plugin from Rust only.
    tauri_plugin::Builder::new(&[])
        .android_path("android")
        .ios_path("ios")
        .build();
}
