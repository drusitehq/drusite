// SPDX-License-Identifier: AGPL-3.0-or-later

fn main() {
    // The updater's public key (see src/updates.rs): a build without the file can't update
    // itself. Its private half is the release workflow's, never in the repository.
    println!("cargo:rerun-if-changed=updater-key.pub");
    if let Ok(key) = std::fs::read_to_string("updater-key.pub") {
        let key = key.trim();
        if !key.is_empty() {
            println!("cargo:rustc-env=DRUSITE_UPDATER_PUBKEY={key}");
        }
    }
    // ScreenCaptureKit's Swift bridge (the computer's sound, on macOS) loads the Swift runtime
    // through @rpath; it's in the system, where nothing points by default.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    }
    // Three commands: `core`, which carries the whole Core API, `recorder`, the native meeting
    // recorder, and `shell`: notifications, the menu bar and running in the background.
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(&["core", "recorder", "shell"])),
    )
    .expect("tauri-build failed");
}
