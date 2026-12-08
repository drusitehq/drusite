// SPDX-License-Identifier: AGPL-3.0-or-later

//! The desktop window keeps its size, place, and maximized or full-screen state from one run to
//! the next, through Tauri's window-state plugin. Phones have no window to keep.
//!
//! The plugin saves the state when the app quits (and when a window is closed) and restores it
//! as the window is made. The window starts hidden (`"visible": false` in tauri.conf.json) and is
//! shown by [`show`] once restored, so it never flashes at the default size first.
//!
//! Not kept: whether the window was hidden or minimized. The plugin doesn't save a minimized
//! window's size or place, so a window quit while minimized comes back where it was before.
//!
//! The app has one window, `main`, and a meeting reminder's floating panel, `reminder`, which
//! isn't kept. The plugin keeps state per window label.

use std::path::PathBuf;

use tauri::{PhysicalPosition, PhysicalSize, Runtime, WebviewWindow, plugin::TauriPlugin};
use tauri_plugin_window_state::{AppHandleExt, StateFlags};

/// Size, place, maximized and full screen; not visibility or decorations.
const KEPT: StateFlags = StateFlags::SIZE
    .union(StateFlags::POSITION)
    .union(StateFlags::MAXIMIZED)
    .union(StateFlags::FULLSCREEN);

/// The file name, in the app's config folder.
const FILE: &str = "window-state.json";

/// How much of the title bar must be on a screen for the window to be left where it was.
const GRIP: i32 = 40;

/// How far a window may reach past its screen and still fit: on Windows the outer size includes
/// invisible resize borders, and on Linux a client-side frame's shadow.
const SLACK: u32 = 32;

pub(crate) fn plugin<R: Runtime>() -> TauriPlugin<R> {
    // The meeting reminder's panel (src/shell.rs) goes where each reminder puts it.
    let builder = tauri_plugin_window_state::Builder::new()
        .with_state_flags(KEPT)
        .with_denylist(&["reminder"]);
    // A run on its own data folder (a test, `cargo xtask launch`) keeps its window there too,
    // apart from the installed app's. The plugin joins the name to its folder, and joining an
    // absolute path gives that path.
    let file = match std::env::var_os("DRUSITE_DATA_DIR") {
        Some(dir) => std::path::absolute(PathBuf::from(dir))
            .unwrap_or_default()
            .join(FILE)
            .to_string_lossy()
            .into_owned(),
        None => FILE.to_owned(),
    };
    builder.with_filename(file).build()
}

/// Saves the window now, before the updater restarts the app. (Quitting saves it too; this
/// doesn't depend on the restart going through the event loop.)
pub(crate) fn save<R: Runtime>(handle: &tauri::AppHandle<R>) {
    if let Err(err) = handle.save_window_state(KEPT) {
        eprintln!("drusite: can't save the window's size and place: {err}");
    }
}

/// Shows the main window once the plugin has restored it, first moving it back onto a screen if
/// the one it was on is gone.
pub(crate) fn show<R: Runtime>(window: &WebviewWindow<R>) {
    if let Err(err) = keep_on_screen(window) {
        eprintln!("drusite: can't check the window is on a screen: {err}");
    }
    if let Err(err) = window.show().and_then(|()| window.set_focus()) {
        eprintln!("drusite: can't show the window: {err}");
    }
}

/// The plugin leaves a window where the OS puts it when none of it is on a screen, but keeps a
/// window that's only a corner on one, and keeps its size even when that's bigger than every
/// screen now connected (a large monitor unplugged).
fn keep_on_screen<R: Runtime>(window: &WebviewWindow<R>) -> tauri::Result<()> {
    if window.is_maximized()? || window.is_fullscreen()? {
        return Ok(());
    }
    let screens: Vec<Rect> = window
        .available_monitors()?
        .iter()
        .map(|m| {
            let area = m.work_area();
            Rect::new(area.position, area.size)
        })
        .collect();
    let primary = window
        .primary_monitor()?
        .map(|m| Rect::new(m.work_area().position, m.work_area().size));
    let now = Rect::new(window.outer_position()?, window.outer_size()?);
    if let Some(to) = placement(now, &screens, primary)
        && to != now
    {
        // Outer and inner size differ by the frame; shrink the inner size by what's cut.
        let inner = window.inner_size()?;
        let width = inner.width.saturating_sub(now.width - to.width);
        let height = inner.height.saturating_sub(now.height - to.height);
        if (width, height) != (inner.width, inner.height) {
            window.set_size(PhysicalSize::new(width, height))?;
        }
        window.set_position(PhysicalPosition::new(to.x, to.y))?;
    }
    Ok(())
}

/// A rectangle on the desktop, in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rect {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

impl Rect {
    fn new(position: PhysicalPosition<i32>, size: PhysicalSize<u32>) -> Self {
        Self {
            x: position.x,
            y: position.y,
            width: size.width,
            height: size.height,
        }
    }

    fn right(self) -> i64 {
        i64::from(self.x) + i64::from(self.width)
    }

    fn bottom(self) -> i64 {
        i64::from(self.y) + i64::from(self.height)
    }

    fn contains(self, x: i64, y: i64) -> bool {
        x >= i64::from(self.x) && x < self.right() && y >= i64::from(self.y) && y < self.bottom()
    }
}

/// Where the window should be: unchanged when its title bar can be grabbed on a screen and it
/// fits that screen; otherwise shrunk to fit and centred on the screen it's on, or on the primary
/// screen when it's on none. `None` when there's no screen to go by.
fn placement(window: Rect, screens: &[Rect], primary: Option<Rect>) -> Option<Rect> {
    // Points along the top edge, a little in from each corner and below the frame.
    let y = i64::from(window.y) + 10;
    let grip = i64::from(GRIP).min(i64::from(window.width) / 2);
    let points = [
        i64::from(window.x) + grip,
        i64::from(window.x) + i64::from(window.width) / 2,
        window.right() - grip,
    ];
    let on = screens
        .iter()
        .copied()
        .find(|s| points.iter().any(|&x| s.contains(x, y)));
    let screen = on.or(primary).or_else(|| screens.first().copied())?;
    let fits = window.width <= screen.width + SLACK && window.height <= screen.height + SLACK;
    if on.is_some() && fits {
        return Some(window);
    }
    let width = window.width.min(screen.width);
    let height = window.height.min(screen.height);
    let centre = |start: i32, outer: u32, inner: u32| {
        i32::try_from(i64::from(start) + (i64::from(outer) - i64::from(inner)) / 2).unwrap_or(start)
    };
    Some(Rect {
        x: centre(screen.x, screen.width, width),
        y: centre(screen.y, screen.height, height),
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::{Rect, placement};

    fn rect(x: i32, y: i32, width: u32, height: u32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    const LAPTOP: Rect = Rect {
        x: 0,
        y: 25,
        width: 1512,
        height: 920,
    };
    /// A monitor to the laptop's right.
    const MONITOR: Rect = Rect {
        x: 1512,
        y: 0,
        width: 2560,
        height: 1415,
    };

    #[test]
    fn a_window_on_a_screen_stays_where_it_is() {
        let window = rect(200, 100, 1100, 760);
        assert_eq!(placement(window, &[LAPTOP], Some(LAPTOP)), Some(window));
        let there = rect(1800, 200, 1400, 900);
        assert_eq!(
            placement(there, &[LAPTOP, MONITOR], Some(LAPTOP)),
            Some(there)
        );
    }

    #[test]
    fn a_window_across_two_screens_stays_where_it_is() {
        let window = rect(1000, 100, 1100, 760);
        assert_eq!(
            placement(window, &[LAPTOP, MONITOR], Some(LAPTOP)),
            Some(window)
        );
    }

    #[test]
    fn a_window_on_an_unplugged_monitor_comes_to_the_primary_screen_and_fits_it() {
        let window = rect(1800, 200, 2000, 1200);
        let to = placement(window, &[LAPTOP], Some(LAPTOP)).unwrap();
        assert_eq!((to.width, to.height), (1512, 920));
        assert_eq!((to.x, to.y), (0, 25));

        let small = rect(1800, 200, 1100, 760);
        let to = placement(small, &[LAPTOP], Some(LAPTOP)).unwrap();
        assert_eq!(to, rect(206, 105, 1100, 760));
    }

    #[test]
    fn a_window_with_only_its_bottom_corner_on_a_screen_is_brought_back() {
        // Above and left of the laptop: only the bottom-right corner shows.
        let window = rect(-1000, -700, 1100, 760);
        let to = placement(window, &[LAPTOP], Some(LAPTOP)).unwrap();
        assert_eq!(to, rect(206, 105, 1100, 760));
    }

    #[test]
    fn a_window_bigger_than_its_screen_is_shrunk_to_fit() {
        let window = rect(10, 30, 1600, 1000);
        let to = placement(window, &[LAPTOP], Some(LAPTOP)).unwrap();
        assert_eq!(to, rect(0, 25, 1512, 920));
    }

    #[test]
    fn a_window_filling_its_screen_with_invisible_borders_stays() {
        // Windows: a window dragged to fill the screen reaches 7px past it on each side.
        let window = rect(-7, 25, 1526, 927);
        assert_eq!(placement(window, &[LAPTOP], Some(LAPTOP)), Some(window));
    }

    #[test]
    fn no_screens_leaves_it_to_the_os() {
        assert_eq!(placement(rect(0, 0, 100, 100), &[], None), None);
    }
}
