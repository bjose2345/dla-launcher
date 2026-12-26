//! The audio player's drawer in a window of its own (ADR 0113). The main
//! window keeps the player and sends the drawer what it shows; the drawer's
//! window sends back what the listener does. Both travel as events between
//! the two windows, so this module only opens, places, raises and closes the
//! window and remembers where the listener left it.
#![cfg_attr(mobile, allow(dead_code))]

use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
#[cfg(desktop)]
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, Window, WindowEvent,
};

pub const AUDIO_PANEL_LABEL: &str = "audio-panel";
pub const AUDIO_PANEL_CLOSED_EVENT: &str = "audio-panel-closed";

const DEFAULT_WIDTH: f64 = 380.0;
const DEFAULT_HEIGHT: f64 = 720.0;
const MIN_WIDTH: f64 = 300.0;
const MIN_HEIGHT: f64 = 360.0;
const GAP: f64 = 12.0;
/// How much of the window's top band must lie on a screen for a remembered
/// place to be used again: enough to grab and move it.
const REACHABLE_WIDTH: f64 = 96.0;
const REACHABLE_HEIGHT: f64 = 32.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Bounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Bounds {
    fn is_finite(&self) -> bool {
        [self.x, self.y, self.width, self.height]
            .iter()
            .all(|value| value.is_finite())
    }

    fn right(&self) -> f64 {
        self.x + self.width
    }

    fn bottom(&self) -> f64 {
        self.y + self.height
    }

    fn overlap(&self, other: &Bounds) -> (f64, f64) {
        let width = self.right().min(other.right()) - self.x.max(other.x);
        let height = self.bottom().min(other.bottom()) - self.y.max(other.y);
        (width.max(0.0), height.max(0.0))
    }

    fn contains_point(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredPanel {
    #[serde(default)]
    bounds: Option<Bounds>,
    #[serde(default)]
    on_top: bool,
}

/// Where the drawer's window opens, in logical pixels. A remembered place is
/// used while its top band can still be reached on a screen, with its size
/// kept within that screen. Otherwise the window opens beside the main
/// window on its screen, right of it where it fits, else left of it, else
/// over the main window's right edge, where the drawer was docked, so the
/// stage stays in sight wherever it can.
pub fn place_panel(remembered: Option<Bounds>, main: Bounds, work_areas: &[Bounds]) -> Bounds {
    let screen_of = |x: f64, y: f64| {
        work_areas
            .iter()
            .find(|area| area.contains_point(x, y))
            .or_else(|| work_areas.first())
            .copied()
    };
    if let Some(stored) = remembered.filter(Bounds::is_finite) {
        let band = Bounds {
            height: REACHABLE_HEIGHT,
            ..stored
        };
        let reachable = work_areas.iter().find(|area| {
            let (width, height) = band.overlap(area);
            width >= REACHABLE_WIDTH.min(stored.width)
                && height >= REACHABLE_HEIGHT.min(band.height)
        });
        if let Some(area) = reachable {
            return Bounds {
                x: stored.x,
                y: stored.y,
                width: clamp_length(stored.width, MIN_WIDTH, area.width),
                height: clamp_length(stored.height, MIN_HEIGHT, area.height),
            };
        }
    }
    let Some(area) = screen_of(main.x + main.width / 2.0, main.y + main.height / 2.0) else {
        return Bounds {
            x: main.right() + GAP,
            y: main.y,
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
        };
    };
    let width = clamp_length(DEFAULT_WIDTH, MIN_WIDTH, area.width);
    let height = clamp_length(
        if main.height.is_finite() && main.height > 0.0 {
            main.height.min(DEFAULT_HEIGHT.max(MIN_HEIGHT))
        } else {
            DEFAULT_HEIGHT
        },
        MIN_HEIGHT,
        area.height,
    );
    let x = if main.right() + GAP + width <= area.right() {
        main.right() + GAP
    } else if main.x - GAP - width >= area.x {
        main.x - GAP - width
    } else {
        (main.right() - width).min(area.right() - width).max(area.x)
    };
    let y = main.y.clamp(area.y, (area.bottom() - height).max(area.y));
    Bounds {
        x,
        y,
        width,
        height,
    }
}

/// An edge or corner of the drawer's window, which has no frame to grab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PanelEdge {
    North,
    South,
    East,
    West,
    NorthEast,
    NorthWest,
    SouthEast,
    SouthWest,
}

impl PanelEdge {
    /// Which sides it moves: -1 the left or top, 1 the right or bottom.
    fn sides(self) -> (i8, i8) {
        match self {
            Self::North => (0, -1),
            Self::South => (0, 1),
            Self::East => (1, 0),
            Self::West => (-1, 0),
            Self::NorthEast => (1, -1),
            Self::NorthWest => (-1, -1),
            Self::SouthEast => (1, 1),
            Self::SouthWest => (-1, 1),
        }
    }
}

/// Where the window is while the pointer that pressed its header (no edge)
/// or one of its edges has moved by `dx`, `dy`. An edge never makes the
/// window smaller than its least size; the opposite edges stay put.
pub fn dragged_bounds(start: Bounds, edge: Option<PanelEdge>, dx: f64, dy: f64) -> Bounds {
    let (dx, dy) = (finite_or_zero(dx), finite_or_zero(dy));
    let Some(edge) = edge else {
        return Bounds {
            x: start.x + dx,
            y: start.y + dy,
            ..start
        };
    };
    let (horizontal, vertical) = edge.sides();
    let mut bounds = start;
    match horizontal {
        1 => bounds.width = (start.width + dx).max(MIN_WIDTH),
        -1 => {
            bounds.width = (start.width - dx).max(MIN_WIDTH);
            bounds.x = start.right() - bounds.width;
        }
        _ => {}
    }
    match vertical {
        1 => bounds.height = (start.height + dy).max(MIN_HEIGHT),
        -1 => {
            bounds.height = (start.height - dy).max(MIN_HEIGHT);
            bounds.y = start.bottom() - bounds.height;
        }
        _ => {}
    }
    bounds
}

fn finite_or_zero(value: f64) -> f64 {
    if value.is_finite() { value } else { 0.0 }
}

/// A length of at least `min` that fits in `max`; a screen smaller than the
/// least usable window gets the whole screen.
fn clamp_length(value: f64, min: f64, max: f64) -> f64 {
    let max = if max.is_finite() && max > 0.0 {
        max
    } else {
        f64::INFINITY
    };
    let value = if value.is_finite() { value } else { min };
    value.max(min).min(max)
}

/// The drawer window's remembered place and whether it stays on top, kept
/// in the player's preferences beside the translator's.
pub struct AudioPanel {
    file: PathBuf,
    stored: Mutex<Option<StoredPanel>>,
    drag: Mutex<Option<PanelDrag>>,
    #[cfg(desktop)]
    opening: Mutex<()>,
}

/// A move or resize the page follows itself, where the window manager cannot
/// take the pointer from the webview (the Chromium build on X11).
#[derive(Debug, Clone, Copy)]
struct PanelDrag {
    edge: Option<PanelEdge>,
    cursor: (f64, f64),
    bounds: Bounds,
}

impl AudioPanel {
    pub fn new(file: PathBuf) -> Self {
        Self {
            file,
            stored: Mutex::new(None),
            drag: Mutex::new(None),
            #[cfg(desktop)]
            opening: Mutex::new(()),
        }
    }

    fn set_drag(&self, drag: Option<PanelDrag>) {
        *self
            .drag
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = drag;
    }

    fn drag(&self) -> Option<PanelDrag> {
        *self
            .drag
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn read(&self) -> StoredPanel {
        let mut stored = self
            .stored
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *stored.get_or_insert_with(|| {
            std::fs::read(&self.file)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<StoredPanel>(&bytes).ok())
                .map(|panel| StoredPanel {
                    bounds: panel.bounds.filter(Bounds::is_finite),
                    on_top: panel.on_top,
                })
                .unwrap_or_default()
        })
    }

    fn change(&self, change: impl FnOnce(&mut StoredPanel)) {
        let mut current = self.read();
        change(&mut current);
        *self
            .stored
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(current);
    }

    fn save(&self) {
        let current = self.read();
        let written = serde_json::to_vec_pretty(&current)
            .map_err(|error| error.to_string())
            .and_then(|bytes| {
                if let Some(folder) = self.file.parent() {
                    std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
                }
                let staged = self.file.with_extension("json.tmp");
                std::fs::write(&staged, bytes).map_err(|error| error.to_string())?;
                std::fs::rename(&staged, &self.file).map_err(|error| error.to_string())
            });
        if let Err(error) = written {
            log::warn!(target: "dla::media", "event=audio_panel_place_not_saved error={error}");
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenAudioPanelRequest {
    pub title: String,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioPanelView {
    pub on_top: bool,
}

#[cfg(desktop)]
const MAX_TITLE_CHARS: usize = 200;

#[cfg(desktop)]
fn panel_state(app: &AppHandle) -> Result<tauri::State<'_, AudioPanel>, String> {
    app.try_state::<AudioPanel>()
        .ok_or_else(|| "the audio panel is unavailable".to_owned())
}

#[cfg(desktop)]
fn window_title(title: &str) -> String {
    let title: String = title
        .chars()
        .filter(|character| !character.is_control())
        .take(MAX_TITLE_CHARS)
        .collect();
    if title.trim().is_empty() {
        "DLA Launcher".to_owned()
    } else {
        title
    }
}

/// A window's place by its frame and its size: the frame's for the main
/// window, the page's for the drawer's, which is the size it is opened with.
#[cfg(desktop)]
fn logical_bounds(window: &WebviewWindow, page_size: bool) -> Option<Bounds> {
    let scale = window.scale_factor().ok()?;
    let position = window.outer_position().ok()?.to_logical::<f64>(scale);
    let size = if page_size {
        window.inner_size()
    } else {
        window.outer_size()
    }
    .ok()?
    .to_logical::<f64>(scale);
    Some(Bounds {
        x: position.x,
        y: position.y,
        width: size.width,
        height: size.height,
    })
}

#[cfg(desktop)]
fn work_areas(window: &WebviewWindow) -> Vec<Bounds> {
    window
        .available_monitors()
        .unwrap_or_default()
        .into_iter()
        .map(|monitor| {
            let scale = monitor.scale_factor();
            let area = monitor.work_area();
            let position = area.position.to_logical::<f64>(scale);
            let size = area.size.to_logical::<f64>(scale);
            Bounds {
                x: position.x,
                y: position.y,
                width: size.width,
                height: size.height,
            }
        })
        .collect()
}

/// Opens the drawer's window, or brings the open one forward.
///
/// Async because WebView2 deadlocks when a synchronous command, which runs on
/// the main thread, creates a window.
#[cfg(desktop)]
#[tauri::command]
pub async fn open_audio_panel(
    app: AppHandle,
    request: OpenAudioPanelRequest,
) -> Result<AudioPanelView, String> {
    let panel = panel_state(&app)?;
    // Off the main thread two requests may meet; the second finds the window.
    let _opening = panel
        .opening
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let stored = panel.read();
    if let Some(open) = app.get_webview_window(AUDIO_PANEL_LABEL) {
        let _ = open.unminimize();
        open.show().map_err(|error| error.to_string())?;
        open.set_focus().map_err(|error| error.to_string())?;
        return Ok(AudioPanelView {
            on_top: stored.on_top,
        });
    }
    let main = app
        .get_webview_window("main")
        .ok_or_else(|| "main window is unavailable".to_owned())?;
    let main_bounds = logical_bounds(&main, false).unwrap_or(Bounds {
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
    });
    let place = place_panel(stored.bounds, main_bounds, &work_areas(&main));
    let window = WebviewWindowBuilder::new(
        &app,
        AUDIO_PANEL_LABEL,
        WebviewUrl::App("index.html".into()),
    )
    .title(window_title(&request.title))
    // The page draws its own header and edges (ADR 0113): the work's title
    // would show twice under a system title bar.
    .decorations(false)
    .background_color(tauri::window::Color(17, 19, 24, 255))
    .inner_size(place.width, place.height)
    .min_inner_size(MIN_WIDTH, MIN_HEIGHT)
    .position(place.x, place.y)
    .resizable(true)
    .always_on_top(stored.on_top)
    .focused(true)
    .build()
    .map_err(|error| error.to_string())?;
    // Window managers may ignore the place asked for at creation.
    let _ = window.set_position(LogicalPosition::new(place.x, place.y));
    let _ = window.set_size(LogicalSize::new(place.width, place.height));
    log::info!(target: "dla::media", "event=audio_panel_opened on_top={}", stored.on_top);
    Ok(AudioPanelView {
        on_top: stored.on_top,
    })
}

/// Closes the drawer's window, if it is open; the drawer docks again.
#[cfg(desktop)]
#[tauri::command]
pub fn close_audio_panel(app: AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window(AUDIO_PANEL_LABEL) {
        remember(&app, &window);
        window.close().map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// Keeps the drawer's window above other windows, or lets it go behind.
#[cfg(desktop)]
#[tauri::command]
pub fn set_audio_panel_on_top(app: AppHandle, on_top: bool) -> Result<AudioPanelView, String> {
    let panel = panel_state(&app)?;
    if let Some(window) = app.get_webview_window(AUDIO_PANEL_LABEL) {
        window
            .set_always_on_top(on_top)
            .map_err(|error| error.to_string())?;
    }
    panel.change(|stored| stored.on_top = on_top);
    panel.save();
    Ok(AudioPanelView { on_top })
}

#[cfg(desktop)]
fn logical_cursor(app: &AppHandle, window: &WebviewWindow) -> Result<(f64, f64), String> {
    let scale = window.scale_factor().map_err(|error| error.to_string())?;
    let cursor = app
        .cursor_position()
        .map_err(|error| error.to_string())?
        .to_logical::<f64>(scale);
    Ok((cursor.x, cursor.y))
}

/// Starts a move (no edge) or a resize the page follows while the button
/// that pressed the header or the edge is held. On the Chromium build the
/// webview keeps the pointer, so the window manager's own move cannot start.
#[cfg(desktop)]
#[tauri::command]
pub async fn begin_audio_panel_drag(app: AppHandle, edge: Option<PanelEdge>) -> Result<(), String> {
    let panel = panel_state(&app)?;
    let window = app
        .get_webview_window(AUDIO_PANEL_LABEL)
        .ok_or_else(|| "the audio panel is not open".to_owned())?;
    let bounds =
        logical_bounds(&window, true).ok_or_else(|| "the audio panel has no place".to_owned())?;
    let cursor = logical_cursor(&app, &window)?;
    panel.set_drag(Some(PanelDrag {
        edge,
        cursor,
        bounds,
    }));
    Ok(())
}

/// Moves or resizes the window to where the pointer is now.
#[cfg(desktop)]
#[tauri::command]
pub async fn follow_audio_panel_drag(app: AppHandle) -> Result<(), String> {
    follow_drag(&app)
}

/// Ends a move or resize where the button was released; the page may have
/// skipped the last motion.
#[cfg(desktop)]
#[tauri::command]
pub async fn end_audio_panel_drag(app: AppHandle) -> Result<(), String> {
    let followed = follow_drag(&app);
    panel_state(&app)?.set_drag(None);
    if let Some(window) = app.get_webview_window(AUDIO_PANEL_LABEL) {
        remember(&app, &window);
    }
    followed
}

#[cfg(desktop)]
fn follow_drag(app: &AppHandle) -> Result<(), String> {
    let panel = panel_state(app)?;
    let (Some(drag), Some(window)) = (panel.drag(), app.get_webview_window(AUDIO_PANEL_LABEL))
    else {
        return Ok(());
    };
    let (x, y) = logical_cursor(app, &window)?;
    let next = dragged_bounds(drag.bounds, drag.edge, x - drag.cursor.0, y - drag.cursor.1);
    window
        .set_position(LogicalPosition::new(next.x, next.y))
        .map_err(|error| error.to_string())?;
    if drag.edge.is_some() {
        window
            .set_size(LogicalSize::new(next.width, next.height))
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[cfg(desktop)]
fn remember(app: &AppHandle, window: &WebviewWindow) {
    let Ok(panel) = panel_state(app) else {
        return;
    };
    if window.is_minimized().unwrap_or(false) || window.is_maximized().unwrap_or(false) {
        return;
    }
    if let Some(bounds) = logical_bounds(window, true) {
        panel.change(|stored| stored.bounds = Some(bounds));
    }
}

/// The drawer window's own events: its place is followed while it
/// moves, kept when it closes, and the main window hears that it closed.
#[cfg(desktop)]
pub fn on_window_event(window: &Window, event: &WindowEvent) {
    let app = window.app_handle();
    match event {
        WindowEvent::Moved(_) | WindowEvent::Resized(_) | WindowEvent::CloseRequested { .. } => {
            if let Some(webview) = app.get_webview_window(AUDIO_PANEL_LABEL) {
                remember(app, &webview);
            }
        }
        WindowEvent::Destroyed => {
            if let Ok(panel) = panel_state(app) {
                panel.save();
            }
            let _ = app.emit_to("main", AUDIO_PANEL_CLOSED_EVENT, ());
            log::info!(target: "dla::media", "event=audio_panel_closed");
        }
        _ => {}
    }
}

/// Keeps the place of a drawer window still open when the launcher ends.
#[cfg(desktop)]
pub fn save_on_exit(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(AUDIO_PANEL_LABEL) {
        remember(app, &window);
        if let Ok(panel) = panel_state(app) {
            panel.save();
        }
    }
}

#[cfg(mobile)]
#[tauri::command]
pub fn open_audio_panel(_request: OpenAudioPanelRequest) -> Result<AudioPanelView, String> {
    Err("the audio panel opens only on desktop".to_owned())
}

#[cfg(mobile)]
#[tauri::command]
pub fn close_audio_panel() -> Result<(), String> {
    Ok(())
}

#[cfg(mobile)]
#[tauri::command]
pub fn set_audio_panel_on_top(_on_top: bool) -> Result<AudioPanelView, String> {
    Err("the audio panel opens only on desktop".to_owned())
}

#[cfg(mobile)]
#[tauri::command]
pub fn begin_audio_panel_drag(_edge: Option<PanelEdge>) -> Result<(), String> {
    Ok(())
}

#[cfg(mobile)]
#[tauri::command]
pub fn follow_audio_panel_drag() -> Result<(), String> {
    Ok(())
}

#[cfg(mobile)]
#[tauri::command]
pub fn end_audio_panel_drag() -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Bounds = Bounds {
        x: 0.0,
        y: 32.0,
        width: 1920.0,
        height: 1048.0,
    };

    fn bounds(x: f64, y: f64, width: f64, height: f64) -> Bounds {
        Bounds {
            x,
            y,
            width,
            height,
        }
    }

    #[cfg(desktop)]
    #[test]
    fn the_window_is_opened_off_the_main_thread() {
        fn is_async<A, B, F: Future>(_: fn(A, B) -> F) {}

        is_async(open_audio_panel);
    }

    #[test]
    fn opens_right_of_the_main_window_where_it_fits() {
        let main = bounds(100.0, 80.0, 1120.0, 720.0);

        assert_eq!(
            place_panel(None, main, &[SCREEN]),
            bounds(1232.0, 80.0, 380.0, 720.0)
        );
    }

    #[test]
    fn opens_left_of_the_main_window_when_the_right_is_full() {
        let main = bounds(600.0, 80.0, 1300.0, 900.0);

        assert_eq!(
            place_panel(None, main, &[SCREEN]),
            bounds(208.0, 80.0, 380.0, 720.0)
        );
    }

    #[test]
    fn opens_over_the_docked_drawer_when_the_main_window_fills_the_screen() {
        let main = bounds(0.0, 32.0, 1920.0, 1048.0);

        let placed = place_panel(None, main, &[SCREEN]);

        assert_eq!(placed, bounds(1540.0, 32.0, 380.0, 720.0));
    }

    #[test]
    fn opens_on_the_screen_of_the_main_window() {
        let second = bounds(1920.0, 0.0, 2560.0, 1440.0);
        let main = bounds(2200.0, 100.0, 1120.0, 600.0);

        assert_eq!(
            place_panel(None, main, &[SCREEN, second]),
            bounds(3332.0, 100.0, 380.0, 600.0)
        );
    }

    #[test]
    fn keeps_a_short_main_window_from_making_a_window_too_small_to_use() {
        let main = bounds(100.0, 100.0, 800.0, 200.0);

        assert_eq!(place_panel(None, main, &[SCREEN]).height, MIN_HEIGHT);
    }

    #[test]
    fn goes_back_to_the_remembered_place() {
        let main = bounds(100.0, 80.0, 1120.0, 720.0);
        let remembered = bounds(40.0, 500.0, 420.0, 520.0);

        assert_eq!(place_panel(Some(remembered), main, &[SCREEN]), remembered);
    }

    #[test]
    fn opens_a_place_kept_by_the_framed_window_at_the_same_corner_and_page_size() {
        let main = bounds(100.0, 80.0, 1120.0, 720.0);
        let kept_with_a_title_bar = bounds(1534.0, 180.0, 380.0, 720.0);

        assert_eq!(
            place_panel(Some(kept_with_a_title_bar), main, &[SCREEN]),
            kept_with_a_title_bar
        );
    }

    #[test]
    fn leaves_a_remembered_place_that_can_no_longer_be_reached() {
        let main = bounds(100.0, 80.0, 1120.0, 720.0);
        let gone_screen = bounds(2400.0, 100.0, 400.0, 700.0);
        let above_the_screen = bounds(300.0, -400.0, 400.0, 420.0);

        for remembered in [gone_screen, above_the_screen] {
            assert_eq!(
                place_panel(Some(remembered), main, &[SCREEN]),
                bounds(1232.0, 80.0, 380.0, 720.0)
            );
        }
    }

    #[test]
    fn fits_a_remembered_size_to_its_screen() {
        let main = bounds(100.0, 80.0, 1120.0, 720.0);
        let remembered = bounds(10.0, 40.0, 4000.0, 100.0);

        assert_eq!(
            place_panel(Some(remembered), main, &[SCREEN]),
            bounds(10.0, 40.0, 1920.0, MIN_HEIGHT)
        );
    }

    #[test]
    fn ignores_a_remembered_place_that_is_not_a_number() {
        let main = bounds(100.0, 80.0, 1120.0, 720.0);
        let broken = bounds(f64::NAN, 40.0, 400.0, 600.0);

        assert_eq!(
            place_panel(Some(broken), main, &[SCREEN]),
            bounds(1232.0, 80.0, 380.0, 720.0)
        );
    }

    #[test]
    fn opens_beside_the_main_window_without_screens_to_measure() {
        let main = bounds(100.0, 80.0, 1120.0, 720.0);

        assert_eq!(
            place_panel(None, main, &[]),
            bounds(1232.0, 80.0, DEFAULT_WIDTH, DEFAULT_HEIGHT)
        );
    }

    #[test]
    fn moves_by_the_header_without_changing_size() {
        let start = bounds(400.0, 200.0, 380.0, 720.0);

        assert_eq!(
            dragged_bounds(start, None, -150.0, 40.0),
            bounds(250.0, 240.0, 380.0, 720.0)
        );
        assert_eq!(
            dragged_bounds(start, None, f64::NAN, 10.0),
            bounds(400.0, 210.0, 380.0, 720.0)
        );
    }

    #[test]
    fn resizes_by_each_edge_and_keeps_the_opposite_edges_still() {
        let start = bounds(400.0, 200.0, 380.0, 720.0);

        assert_eq!(
            dragged_bounds(start, Some(PanelEdge::East), 50.0, 99.0),
            bounds(400.0, 200.0, 430.0, 720.0)
        );
        assert_eq!(
            dragged_bounds(start, Some(PanelEdge::West), -50.0, 99.0),
            bounds(350.0, 200.0, 430.0, 720.0)
        );
        assert_eq!(
            dragged_bounds(start, Some(PanelEdge::South), 99.0, -20.0),
            bounds(400.0, 200.0, 380.0, 700.0)
        );
        assert_eq!(
            dragged_bounds(start, Some(PanelEdge::North), 99.0, -30.0),
            bounds(400.0, 170.0, 380.0, 750.0)
        );
        assert_eq!(
            dragged_bounds(start, Some(PanelEdge::NorthWest), 20.0, 20.0),
            bounds(420.0, 220.0, 360.0, 700.0)
        );
        assert_eq!(
            dragged_bounds(start, Some(PanelEdge::SouthEast), 20.0, 20.0),
            bounds(400.0, 200.0, 400.0, 740.0)
        );
    }

    #[test]
    fn never_resizes_below_the_least_size() {
        let start = bounds(400.0, 200.0, 380.0, 720.0);

        assert_eq!(
            dragged_bounds(start, Some(PanelEdge::NorthWest), 500.0, 900.0),
            bounds(780.0 - MIN_WIDTH, 920.0 - MIN_HEIGHT, MIN_WIDTH, MIN_HEIGHT)
        );
        assert_eq!(
            dragged_bounds(start, Some(PanelEdge::SouthEast), -500.0, -900.0),
            bounds(400.0, 200.0, MIN_WIDTH, MIN_HEIGHT)
        );
    }

    #[test]
    fn reads_the_edges_the_page_names() {
        for (name, edge) in [
            ("\"north\"", PanelEdge::North),
            ("\"southWest\"", PanelEdge::SouthWest),
            ("\"northEast\"", PanelEdge::NorthEast),
        ] {
            assert_eq!(serde_json::from_str::<PanelEdge>(name).unwrap(), edge);
        }
        assert!(serde_json::from_str::<PanelEdge>("\"NorthEast\"").is_err());
    }

    #[test]
    fn keeps_its_place_and_on_top_in_a_file() {
        let folder = std::env::temp_dir().join(format!("dla-audio-panel-{}", std::process::id()));
        let file = folder.join("preferences/audio-panel.json");
        let _ = std::fs::remove_dir_all(&folder);
        let panel = AudioPanel::new(file.clone());
        assert_eq!(panel.read(), StoredPanel::default());

        panel.change(|stored| {
            stored.bounds = Some(bounds(10.0, 20.0, 400.0, 600.0));
            stored.on_top = true;
        });
        panel.save();

        let again = AudioPanel::new(file.clone());
        assert_eq!(
            again.read(),
            StoredPanel {
                bounds: Some(bounds(10.0, 20.0, 400.0, 600.0)),
                on_top: true,
            }
        );
        std::fs::write(&file, b"{\"bounds\":{\"x\":1,\"y\":2},\"onTop\":true}").unwrap();
        assert_eq!(AudioPanel::new(file).read(), StoredPanel::default());
        let _ = std::fs::remove_dir_all(&folder);
    }
}
