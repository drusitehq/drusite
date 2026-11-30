// SPDX-License-Identifier: AGPL-3.0-or-later

//! The launch check: start the desktop app as a person would, on a new data folder and with the
//! system's own key store (no `DRUSITE_BENCH_KEY_FILE`), and wait until its UI reports a page or
//! the empty workspace on screen, which it can only do once the store is open. Then again on the
//! same folder: the store opens only if the key store gave back the key it made the first time.
//!
//! Before the second launch it also leaves a saved window size and place in the data folder, and
//! checks the window opened at them (the app reports its window in the ready file). Saving them
//! on quit isn't checked here: the app is killed, not quit.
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

/// The window the second launch should open at: x, y, inner width and height, in physical
/// pixels. Small enough for xvfb-run's default 640x480 screen; above the window's minimum size.
const SAVED_WINDOW: [i64; 4] = [30, 40, 520, 380];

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
        if round == 2 {
            let [x, y, width, height] = SAVED_WINDOW;
            let saved = format!(
                "{{\"main\": {{\"width\": {width}, \"height\": {height}, \"x\": {x}, \"y\": {y}, \
                 \"prev_x\": {x}, \"prev_y\": {y}, \"maximized\": false, \"visible\": true, \
                 \"decorated\": true, \"fullscreen\": false}}}}"
            );
            std::fs::write(data_dir.join("window-state.json"), saved)?;
        }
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
        let window = reported_window(&ready_file)?;
        println!("launch {round}: the window is at {window:?} (x, y, width, height)");
        if round == 2 && window != Some(SAVED_WINDOW) {
            bail!("launch 2: the window opened at {window:?}, not at the saved {SAVED_WINDOW:?}");
        }
        drop(child);
        // Let the old process go before the next one opens the store.
        std::thread::sleep(Duration::from_secs(2));
    }
    Ok(true)
}

/// The window line of the ready file, once the whole file is written.
fn reported_window(ready_file: &std::path::Path) -> Result<Option<[i64; 4]>> {
    let start = Instant::now();
    loop {
        let text = std::fs::read_to_string(ready_file)?;
        if let Some(line) = text.lines().find_map(|l| l.strip_prefix("window "))
            && text.ends_with('\n')
        {
            let numbers: Vec<i64> = line.split(' ').map(str::parse).collect::<Result<_, _>>()?;
            return Ok(numbers.try_into().ok());
        }
        if start.elapsed() > Duration::from_secs(5) {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
