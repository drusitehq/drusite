// SPDX-License-Identifier: AGPL-3.0-or-later

//! The launch check: start the desktop app as a person would, on a new data folder and with the
//! system's own key store (no `DRUSITE_BENCH_KEY_FILE`), and wait until its UI reports a page or
//! the empty workspace on screen, which it can only do once the store is open. Then again on the
//! same folder: the store opens only if the key store gave back the key it made the first time.
//!
//! On Linux it needs a display and a Secret Service (CI starts Xvfb and GNOME Keyring in a D-Bus
//! session); on Windows, a signed-in user's Credential Manager. On a Mac it would use the real
//! app's Keychain item (and may ask for it), so run it there only on a machine you test on.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};

use crate::ram::{build_app, target_dir};
use crate::spawn::App;

const READY_TIMEOUT: Duration = Duration::from_secs(120);

pub(crate) fn run(app: Option<PathBuf>) -> Result<bool> {
    let app = match app {
        Some(app) => app,
        None => build_app()?,
    };
    let work = target_dir().join("launch");
    let data_dir = work.join("data");
    if data_dir.exists() {
        std::fs::remove_dir_all(&data_dir)?;
    }
    std::fs::create_dir_all(&data_dir)?;
    let ready_file = work.join("app-ready");
    for (round, what) in [(1, "a new store"), (2, "the same store again")] {
        let _ = std::fs::remove_file(&ready_file);
        println!("launch: starting {} on {what}", app.display());
        let envs = [
            ("DRUSITE_DATA_DIR", data_dir.as_os_str()),
            ("DRUSITE_BENCH_READY_FILE", ready_file.as_os_str()),
        ];
        let mut child = App::spawn(&app, &envs)?;
        let start = Instant::now();
        while !ready_file.exists() {
            if let Some(status) = child.exited()? {
                bail!("launch {round}: the app exited before it opened its store ({status})");
            }
            if start.elapsed() > READY_TIMEOUT {
                bail!(
                    "launch {round}: the app hadn't opened its store after {}s; its output above \
                     says why",
                    READY_TIMEOUT.as_secs()
                );
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        println!(
            "launch {round}: the store opened, ready after {:.1}s",
            start.elapsed().as_secs_f64()
        );
        drop(child);
        // Let the old process go before the next one opens the store.
        std::thread::sleep(Duration::from_secs(2));
    }
    Ok(true)
}
