// SPDX-License-Identifier: AGPL-3.0-or-later

fn main() {
    // ScreenCaptureKit's Swift bridge (the computer's sound, on macOS) loads the Swift runtime
    // through @rpath; it's in the system, where nothing points by default.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    }
    // Two commands: `core`, which carries the whole Core API, and `recorder`, the native
    // meeting recorder.
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(&["core", "recorder"])),
    )
    .expect("tauri-build failed");
}
