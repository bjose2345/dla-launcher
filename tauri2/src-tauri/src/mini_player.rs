//! The mini player (ADR 0114): a program of its own that draws a small bar
//! above other windows while the launcher is minimized. This module finds and
//! starts it, writes it what the player plays as JSON lines, hands the presses
//! it writes back to the page, and tells the page when the main window is
//! minimized or restored, which no runtime reports as a window event.
#![cfg_attr(mobile, allow(dead_code))]

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
#[cfg(desktop)]
use tauri::{AppHandle, Emitter, Manager};

pub const MINI_PLAYER_EVENT: &str = "mini-player";
const PROGRAM: &str = "dla-miniplayer";
/// Another build of the program, for trials; the packaged one otherwise.
const PROGRAM_OVERRIDE: &str = "DLA_MINIPLAYER_BINARY";
const PROTOCOL: u32 = 2;
const MAX_LINE_BYTES: usize = 16 * 1024;
const MAX_TEXT_CHARS: usize = 300;
const MAX_LABEL_CHARS: usize = 80;
const MAX_STDERR_CHARS: usize = 300;
const MAX_STDERR_LINES: usize = 200;
/// Exit codes after which the same program would only fail again: another
/// protocol (2), nothing to draw with (3), no X11 display (4), no font (5).
const GIVE_UP_CODES: [i32; 4] = [2, 3, 4, 5];
/// Ends nobody asked for after which the bar is not offered again until the
/// launcher starts anew: never a loop of starts after a crash.
const MAX_CRASHES: u32 = 3;
const QUEUED_LINES: usize = 64;
const QUIT_GRACE: Duration = Duration::from_secs(2);
const EXIT_WAIT: Duration = Duration::from_secs(1);
const EXIT_POLL: Duration = Duration::from_millis(50);
const MINIMIZE_POLL: Duration = Duration::from_millis(250);
/// The bar draws the cover as a 48 logical pixel square; the file is the
/// picture's middle square, with room for 2x and 3x screens and well inside
/// the program's limits.
const COVER_EDGE: u32 = 256;
const COVER_FORMAT: &str = "mini-cover-v2";
/// Pictures of one kind asked for by request before the next kind has its
/// turn: a work of the catalog names about ten thumbnails on two hosts, and
/// the first ones are often gone.
const COVER_REQUESTS: usize = 12;
/// After this long no further request starts, as the track waits for its
/// cover; pictures already held still count.
const COVER_TIME: Duration = Duration::from_secs(6);
/// The small pictures the related works' cards show, every one of them
/// before any main picture, then the cover the user gave the work.
const COVER_KINDS: [CoverKind; 3] = [CoverKind::Thumbnail, CoverKind::Catalog, CoverKind::Own];
/// The waveform as the bar draws it: this many peaks from 0 to 1.
const WAVEFORM_PEAKS: usize = 96;
/// The bar's size as the program opens it and its first distance from the
/// work area's edges, in logical pixels (ADR 0114). With captions on it grows
/// to 211 high, upward from its bottom edge in the lower half of the work
/// area, so a work area 227 high holds it grown too.
const BAR_WIDTH: f64 = 470.0;
const BAR_HEIGHT: f64 = 94.0;
const FIRST_PLACE_MARGIN: f64 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BarCommand {
    PlayPause,
    Previous,
    Next,
    Restore,
    Close,
}

/// What the page hears, as the `mini-player` event.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum MiniPlayerEvent {
    Command {
        name: BarCommand,
    },
    Seek {
        position: f64,
    },
    /// The bar went away without being asked to.
    Ended,
    /// The bar will not show again until the launcher starts anew.
    Unavailable,
    Minimized {
        minimized: bool,
    },
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MiniPlayerLabels {
    pub title: String,
    pub previous: String,
    pub play: String,
    pub pause: String,
    pub next: String,
    pub restore: String,
    pub close: String,
    pub seek: String,
}

impl MiniPlayerLabels {
    fn cleaned(&self) -> Self {
        let clean = |text: &str| plain(text, MAX_LABEL_CHARS);
        Self {
            title: clean(&self.title),
            previous: clean(&self.previous),
            play: clean(&self.play),
            pause: clean(&self.pause),
            next: clean(&self.next),
            restore: clean(&self.restore),
            close: clean(&self.close),
            seek: clean(&self.seek),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShowMiniPlayerRequest {
    pub labels: MiniPlayerLabels,
    /// The launcher's accent colour as the page has it, `#rrggbb`.
    #[serde(default)]
    pub accent: Option<String>,
    pub minimize: bool,
}

/// An accent the bar can take: `#` and six hex digits, else none.
fn accent_colour(text: Option<&str>) -> Option<String> {
    let text = text?;
    let digits = text.strip_prefix('#')?;
    (digits.len() == 6 && digits.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| format!("#{}", digits.to_ascii_lowercase()))
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MiniPlayerView {
    pub available: bool,
    pub running: bool,
}

/// What the page sends while the bar shows, besides the track.
#[derive(Debug, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum MiniPlayerMessage {
    Playback {
        playing: bool,
        position: f64,
        duration: Option<f64>,
    },
    Line {
        japanese: Option<String>,
        romaji: Option<String>,
        english: Option<String>,
    },
    /// The track's waveform; none clears it.
    Waveform {
        #[serde(default)]
        peaks: Option<Vec<f64>>,
    },
    /// Whether the line can show: subtitles chosen and there for the track.
    Captions { on: bool },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum CoverSource {
    /// One of the catalog's small pictures, read through the cover cache:
    /// its own address or the cover protocol's address the page shows it by.
    Thumbnail { url: String },
    /// One of the catalog's main pictures, read the same way.
    Catalog { url: String },
    /// The cover the user gave a work outside the catalog.
    Own {
        installation_id: String,
        artwork_id: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CoverKind {
    Thumbnail,
    Catalog,
    Own,
}

impl CoverKind {
    fn name(self) -> &'static str {
        match self {
            Self::Thumbnail => "thumbnail",
            Self::Catalog => "main",
            Self::Own => "own",
        }
    }
}

/// What looking for a cover cost, and the last picture that failed.
#[derive(Default)]
struct CoverSearch {
    requests: usize,
    failure: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MiniPlayerTrack {
    pub work_title: String,
    pub track_title: String,
    pub track_number: Option<u32>,
    pub track_count: Option<u32>,
    pub duration: Option<f64>,
    /// The pictures to try, each kind in the page's order.
    #[serde(default)]
    pub covers: Vec<CoverSource>,
}

impl CoverSource {
    /// The source the cover cache or the work's own artwork is read by.
    fn resolved(&self) -> Result<Self, String> {
        let source =
            |url| crate::cover_protocol::catalog_source(url).map_err(|error| error.to_string());
        match self {
            Self::Thumbnail { url } => source(url).map(|url| Self::Thumbnail { url }),
            Self::Catalog { url } => source(url).map(|url| Self::Catalog { url }),
            Self::Own { .. } => Ok(self.clone()),
        }
    }

    fn kind(&self) -> CoverKind {
        match self {
            Self::Thumbnail { .. } => CoverKind::Thumbnail,
            Self::Catalog { .. } => CoverKind::Catalog,
            Self::Own { .. } => CoverKind::Own,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub x: i32,
    pub y: i32,
}

/// A rectangle of the desktop in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Area {
    fn contains(&self, x: i64, y: i64) -> bool {
        x >= i64::from(self.x)
            && x < i64::from(self.x) + i64::from(self.width)
            && y >= i64::from(self.y)
            && y < i64::from(self.y) + i64::from(self.height)
    }
}

/// Where the bar opens before the player has moved it: the bottom right of
/// the work area of the screen under the middle of the main window, else of
/// the first screen, in the desktop's physical pixels as the protocol takes
/// places. Without a place the program would open on the primary screen,
/// which need not be the one the player uses.
pub fn first_place(main: Option<Area>, screens: &[(Area, f64)]) -> Option<Place> {
    let middle = main.map(|main| {
        (
            i64::from(main.x) + i64::from(main.width) / 2,
            i64::from(main.y) + i64::from(main.height) / 2,
        )
    });
    let (area, scale) = middle
        .and_then(|(x, y)| screens.iter().find(|(area, _)| area.contains(x, y)))
        .or_else(|| screens.first())
        .copied()?;
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let physical = |length: f64| (length * scale).round() as i64;
    let right = i64::from(area.x) + i64::from(area.width);
    let bottom = i64::from(area.y) + i64::from(area.height);
    let x = (right - physical(FIRST_PLACE_MARGIN + BAR_WIDTH)).max(i64::from(area.x));
    let y = (bottom - physical(FIRST_PLACE_MARGIN + BAR_HEIGHT)).max(i64::from(area.y));
    Some(Place {
        x: i32::try_from(x).ok()?,
        y: i32::try_from(y).ok()?,
    })
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct StoredPlayer {
    place: Option<Place>,
}

#[derive(Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum ToProgram<'a> {
    Hello {
        protocol: u32,
        labels: &'a MiniPlayerLabels,
        #[serde(skip_serializing_if = "Option::is_none")]
        accent: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        place: Option<Place>,
    },
    Track {
        work_title: String,
        track_title: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        track_number: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        track_count: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        cover: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        duration: Option<f64>,
    },
    Playback {
        playing: bool,
        position: f64,
        #[serde(skip_serializing_if = "Option::is_none")]
        duration: Option<f64>,
    },
    Line {
        #[serde(skip_serializing_if = "Option::is_none")]
        japanese: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        romaji: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        english: Option<String>,
    },
    Waveform {
        #[serde(skip_serializing_if = "Option::is_none")]
        peaks: Option<Vec<f64>>,
    },
    Captions {
        on: bool,
    },
    Quit,
}

#[derive(Debug, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum FromProgram {
    Ready {
        #[serde(default)]
        version: String,
        #[serde(default)]
        protocol: u32,
        #[serde(default)]
        japanese_font: bool,
    },
    Unsupported {
        #[serde(default)]
        protocol: u32,
    },
    Command {
        name: BarCommand,
    },
    Seek {
        position: f64,
    },
    Moved {
        x: i32,
        y: i32,
    },
    #[serde(other)]
    Unknown,
}

type Sink = Arc<dyn Fn(MiniPlayerEvent) + Send + Sync>;

/// The one mini player program of this launcher, if it runs.
pub struct MiniPlayer {
    inner: Arc<Inner>,
}

struct Inner {
    program: Option<PathBuf>,
    place_file: PathBuf,
    cover_folder: PathBuf,
    sink: Sink,
    state: Mutex<HostState>,
    watching: Mutex<Option<Arc<AtomicBool>>>,
    /// The button minimized the launcher for the bar.
    hid_launcher: AtomicBool,
    /// The last list of pictures a cover was found for, and its file.
    cover: Mutex<Option<(Vec<CoverSource>, PathBuf)>>,
}

#[derive(Default)]
struct HostState {
    running: Option<Running>,
    runs: u64,
    gave_up: bool,
    crashes: u32,
    place: Option<Option<Place>>,
}

struct Running {
    run: u64,
    child: Arc<Mutex<Child>>,
    lines: Option<SyncSender<String>>,
    /// Asked to end (a quit, or the bar's own close): its end is no crash.
    ending: bool,
}

impl MiniPlayer {
    pub fn new(
        program: Option<PathBuf>,
        place_file: PathBuf,
        cover_folder: PathBuf,
        sink: impl Fn(MiniPlayerEvent) + Send + Sync + 'static,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                program,
                place_file,
                cover_folder,
                sink: Arc::new(sink),
                state: Mutex::new(HostState::default()),
                watching: Mutex::new(None),
                hid_launcher: AtomicBool::new(false),
                cover: Mutex::new(None),
            }),
        }
    }

    pub fn view(&self) -> MiniPlayerView {
        let state = self.inner.lock();
        MiniPlayerView {
            available: self.inner.program.is_some() && !state.gave_up,
            running: state
                .running
                .as_ref()
                .is_some_and(|running| !running.ending),
        }
    }

    /// Starts the program unless it runs; never a second copy. `first` is
    /// where it opens while the player has never moved it.
    pub fn show(
        &self,
        labels: &MiniPlayerLabels,
        accent: Option<&str>,
        first: Option<Place>,
    ) -> bool {
        Inner::show(&self.inner, labels, accent_colour(accent).as_deref(), first)
    }

    /// Asks the program to end: `quit`, then its stdin closes.
    pub fn hide(&self) {
        self.inner.hid_launcher.store(false, Ordering::SeqCst);
        self.inner.stop();
    }

    /// Notes that the launcher minimized itself for the bar, so that a bar
    /// that goes by itself (a crash, a refused start) gives the launcher
    /// back instead of leaving the player with neither.
    pub fn hid_launcher(&self) {
        self.inner.hid_launcher.store(true, Ordering::SeqCst);
    }

    /// Whether the launcher still owes the player its window; asks once.
    pub fn take_hid_launcher(&self) -> bool {
        self.inner.hid_launcher.swap(false, Ordering::SeqCst)
    }

    /// Whether this event brings the launcher's window back: the bar's own
    /// restore, or a bar gone by itself while the button kept the launcher
    /// down. A bar the player closed leaves it down.
    pub fn gives_back_launcher(&self, event: &MiniPlayerEvent) -> bool {
        match event {
            MiniPlayerEvent::Command {
                name: BarCommand::Restore,
            } => {
                self.take_hid_launcher();
                true
            }
            MiniPlayerEvent::Ended | MiniPlayerEvent::Unavailable => self.take_hid_launcher(),
            MiniPlayerEvent::Minimized { minimized: false } => {
                self.take_hid_launcher();
                false
            }
            _ => false,
        }
    }

    pub fn send(&self, message: MiniPlayerMessage) {
        let line = match message {
            MiniPlayerMessage::Playback {
                playing,
                position,
                duration,
            } => ToProgram::Playback {
                playing,
                position: seconds(position),
                duration: duration.map(seconds).filter(|value| *value > 0.0),
            },
            MiniPlayerMessage::Line {
                japanese,
                romaji,
                english,
            } => ToProgram::Line {
                japanese: text_row(japanese),
                romaji: text_row(romaji),
                english: text_row(english),
            },
            MiniPlayerMessage::Waveform { peaks: None } => ToProgram::Waveform { peaks: None },
            MiniPlayerMessage::Waveform { peaks: Some(peaks) } => {
                if peaks.len() != WAVEFORM_PEAKS {
                    log::debug!(
                        target: "dla::media",
                        "event=mini_player_waveform_skipped peaks={}",
                        peaks.len()
                    );
                    return;
                }
                ToProgram::Waveform {
                    peaks: Some(peaks.into_iter().map(peak).collect()),
                }
            }
            MiniPlayerMessage::Captions { on } => ToProgram::Captions { on },
        };
        self.inner.queue(&line);
    }

    /// Sends the track; `cover` is the file `cover_file` gave, none for the
    /// bar's own mark.
    pub fn send_track(&self, track: &MiniPlayerTrack, cover: Option<&Path>) {
        self.inner.queue(&ToProgram::Track {
            work_title: plain(&track.work_title, MAX_TEXT_CHARS),
            track_title: plain(&track.track_title, MAX_TEXT_CHARS),
            track_number: track.track_number,
            track_count: track.track_count,
            cover: cover.and_then(Path::to_str),
            duration: track.duration.map(seconds).filter(|value| *value > 0.0),
        });
    }

    /// A small JPEG of the track's cover in the cache folder, drawn once per
    /// picture: the program takes only a file within its limits. The kinds
    /// go in `COVER_KINDS`' order, each in the page's order: first a picture
    /// `held` has without a request, then the ones `load` asks for, within
    /// `COVER_REQUESTS` of a kind and `COVER_TIME` in all. A picture that
    /// cannot be read gives way to the next, and one line tells of it. The
    /// same list keeps its cover, so an album's tracks ask once.
    pub fn cover_file(
        &self,
        sources: &[CoverSource],
        held: impl Fn(&CoverSource) -> Option<Vec<u8>>,
        load: impl Fn(&CoverSource) -> Result<Vec<u8>, String>,
    ) -> Option<PathBuf> {
        if let Some(file) = self.inner.kept_cover(sources) {
            return Some(file);
        }
        let mut search = CoverSearch::default();
        let drawn = self.search_cover(sources, COVER_TIME, &mut search, held, load);
        if let Some(error) = search.failure {
            log::warn!(
                target: "dla::media",
                "event=mini_player_cover_failed tries={} found={} error={error}",
                search.requests,
                drawn.as_ref().map_or("none", |(kind, _)| kind.name())
            );
        }
        let (_, file) = drawn?;
        remove_other_covers(&self.inner.cover_folder, &file);
        self.inner.keep_cover(sources, &file);
        Some(file)
    }

    fn search_cover(
        &self,
        sources: &[CoverSource],
        time: Duration,
        search: &mut CoverSearch,
        held: impl Fn(&CoverSource) -> Option<Vec<u8>>,
        load: impl Fn(&CoverSource) -> Result<Vec<u8>, String>,
    ) -> Option<(CoverKind, PathBuf)> {
        let started = Instant::now();
        for kind in COVER_KINDS {
            let mut missing = Vec::new();
            for source in sources.iter().filter(|source| source.kind() == kind) {
                let source = match source.resolved() {
                    Ok(source) => source,
                    Err(error) => {
                        search.failure = Some(error);
                        continue;
                    }
                };
                let file = self.cover_path(&source);
                if file.is_file() {
                    return Some((kind, file));
                }
                match held(&source).map(|bytes| draw_cover(&file, &bytes)) {
                    Some(Ok(())) => return Some((kind, file)),
                    Some(Err(error)) => search.failure = Some(error),
                    None => missing.push((source, file)),
                }
            }
            for (source, file) in missing.into_iter().take(COVER_REQUESTS) {
                if kind != CoverKind::Own && started.elapsed() >= time {
                    break;
                }
                search.requests += 1;
                match load(&source).and_then(|bytes| draw_cover(&file, &bytes)) {
                    Ok(()) => return Some((kind, file)),
                    Err(error) => search.failure = Some(error),
                }
            }
        }
        None
    }

    fn cover_path(&self, source: &CoverSource) -> PathBuf {
        let mut hasher = DefaultHasher::new();
        COVER_FORMAT.hash(&mut hasher);
        source.hash(&mut hasher);
        self.inner
            .cover_folder
            .join(format!("cover-{:016x}.jpg", hasher.finish()))
    }

    /// Follows whether the main window is minimized while `on`, and tells the
    /// page each change after the first look.
    pub fn watch(&self, on: bool, minimized: impl Fn() -> Option<bool> + Send + 'static) {
        let mut watching = self
            .inner
            .watching
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !on {
            if let Some(stop) = watching.take() {
                stop.store(true, Ordering::Relaxed);
            }
            return;
        }
        if watching.is_some() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let sink = Arc::clone(&self.inner.sink);
        let started = thread::Builder::new()
            .name("dla-miniplayer-watch".to_owned())
            .spawn(move || {
                let mut last = None;
                while !stopped.load(Ordering::Relaxed) {
                    if let Some(now) = minimized() {
                        if last.is_some_and(|before| before != now) {
                            sink(MiniPlayerEvent::Minimized { minimized: now });
                        }
                        last = Some(now);
                    }
                    thread::sleep(MINIMIZE_POLL);
                }
            });
        match started {
            Ok(_) => *watching = Some(stop),
            Err(error) => {
                log::warn!(target: "dla::media", "event=mini_player_watch_failed error={error}");
            }
        }
    }

    /// Ends the program with the launcher, waiting a moment for it to go.
    pub fn end(&self) {
        self.watch(false, || None);
        let child = self
            .inner
            .lock()
            .running
            .as_ref()
            .map(|running| Arc::clone(&running.child));
        self.inner.stop();
        let Some(child) = child else {
            return;
        };
        let deadline = Instant::now() + EXIT_WAIT;
        while Instant::now() < deadline {
            if !matches!(lock_child(&child).try_wait(), Ok(None)) {
                return;
            }
            thread::sleep(EXIT_POLL);
        }
        let _ = lock_child(&child).kill();
    }

    #[cfg(all(test, unix))]
    fn is_running(&self) -> bool {
        self.inner.lock().running.is_some()
    }
}

impl Inner {
    fn kept_cover(&self, sources: &[CoverSource]) -> Option<PathBuf> {
        self.cover
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .filter(|(kept, file)| kept == sources && file.is_file())
            .map(|(_, file)| file.clone())
    }

    fn keep_cover(&self, sources: &[CoverSource], file: &Path) {
        *self
            .cover
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            Some((sources.to_vec(), file.to_path_buf()));
    }

    fn lock(&self) -> MutexGuard<'_, HostState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn show(
        this: &Arc<Self>,
        labels: &MiniPlayerLabels,
        accent: Option<&str>,
        first: Option<Place>,
    ) -> bool {
        let Some(program) = this.program.clone() else {
            return false;
        };
        let mut state = this.lock();
        if state.gave_up {
            return false;
        }
        if let Some(running) = state.running.take() {
            if !running.ending {
                state.running = Some(running);
                return true;
            }
            let _ = lock_child(&running.child).kill();
        }
        let started = Command::new(&program)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match started {
            Ok(child) => child,
            Err(error) => {
                state.gave_up = true;
                drop(state);
                log::warn!(target: "dla::media", "event=mini_player_start_failed error={error}");
                (this.sink)(MiniPlayerEvent::Unavailable);
                return false;
            }
        };
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            let _ = child.kill();
            return false;
        };
        state.runs += 1;
        let run = state.runs;
        let child = Arc::new(Mutex::new(child));
        let lines = write_lines(stdin);
        let place = this.place(&mut state).or(first);
        state.running = Some(Running {
            run,
            child: Arc::clone(&child),
            lines: Some(lines),
            ending: false,
        });
        drop(state);
        log::info!(target: "dla::media", "event=mini_player_started run={run}");
        log_stderr(stderr, run);
        let reader = Arc::clone(this);
        if let Err(error) = thread::Builder::new()
            .name("dla-miniplayer-out".to_owned())
            .spawn(move || reader.read(run, stdout, child))
        {
            log::warn!(target: "dla::media", "event=mini_player_reader_failed error={error}");
        }
        this.queue(&ToProgram::Hello {
            protocol: PROTOCOL,
            labels: &labels.cleaned(),
            accent,
            place,
        });
        true
    }

    fn queue(&self, message: &ToProgram<'_>) {
        let Ok(line) = serde_json::to_string(message) else {
            return;
        };
        if line.len() > MAX_LINE_BYTES {
            log::warn!(target: "dla::media", "event=mini_player_line_dropped bytes={}", line.len());
            return;
        }
        let state = self.lock();
        let Some(lines) = state
            .running
            .as_ref()
            .filter(|running| !running.ending)
            .and_then(|running| running.lines.as_ref())
        else {
            return;
        };
        if let Err(TrySendError::Full(_)) = lines.try_send(line) {
            log::debug!(target: "dla::media", "event=mini_player_line_dropped reason=busy");
        }
    }

    fn stop(&self) {
        let mut state = self.lock();
        let Some(running) = state.running.as_mut().filter(|running| !running.ending) else {
            return;
        };
        running.ending = true;
        if let Some(lines) = running.lines.take()
            && let Ok(quit) = serde_json::to_string(&ToProgram::Quit)
        {
            let _ = lines.try_send(quit);
        }
        let child = Arc::clone(&running.child);
        let run = running.run;
        drop(state);
        let _ = thread::Builder::new()
            .name("dla-miniplayer-quit".to_owned())
            .spawn(move || {
                thread::sleep(QUIT_GRACE);
                let mut child = lock_child(&child);
                if matches!(child.try_wait(), Ok(None)) {
                    log::warn!(target: "dla::media", "event=mini_player_killed run={run}");
                    let _ = child.kill();
                }
            });
    }

    fn read(self: Arc<Self>, run: u64, stdout: impl Read, child: Arc<Mutex<Child>>) {
        let mut input = BufReader::new(stdout);
        let mut buffer = Vec::new();
        let mut skipped = 0_usize;
        loop {
            match read_line(&mut input, &mut buffer) {
                Ok(Line::Text(text)) => {
                    if text.trim().is_empty() {
                        continue;
                    }
                    match serde_json::from_str::<FromProgram>(&text) {
                        Ok(FromProgram::Unknown) | Err(_) => skipped += 1,
                        Ok(message) => self.answer(run, message),
                    }
                }
                Ok(Line::Skipped) => skipped += 1,
                Ok(Line::End) | Err(_) => break,
            }
        }
        if skipped > 0 {
            log::warn!(target: "dla::media", "event=mini_player_lines_skipped run={run} count={skipped}");
        }
        let status = loop {
            match lock_child(&child).try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) => {}
                Err(_) => break None,
            }
            thread::sleep(EXIT_POLL);
        };
        self.ended(run, status);
    }

    fn answer(&self, run: u64, message: FromProgram) {
        match message {
            FromProgram::Ready {
                version,
                protocol,
                japanese_font,
            } => {
                let version: String = version
                    .chars()
                    .filter(|character| {
                        character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '+')
                    })
                    .take(32)
                    .collect();
                if protocol != PROTOCOL {
                    log::warn!(
                        target: "dla::media",
                        "event=mini_player_unsupported run={run} version={version} protocol={protocol}"
                    );
                    self.give_up(run);
                    return;
                }
                log::info!(
                    target: "dla::media",
                    "event=mini_player_ready run={run} version={version} protocol={protocol} japanese_font={japanese_font}"
                );
            }
            FromProgram::Unsupported { protocol } => {
                log::warn!(target: "dla::media", "event=mini_player_unsupported run={run} protocol={protocol}");
            }
            FromProgram::Command { name } => {
                {
                    let mut state = self.lock();
                    let Some(running) = state
                        .running
                        .as_mut()
                        .filter(|running| running.run == run && !running.ending)
                    else {
                        return;
                    };
                    if name == BarCommand::Close {
                        running.ending = true;
                        running.lines = None;
                    }
                }
                (self.sink)(MiniPlayerEvent::Command { name });
                if name == BarCommand::Restore {
                    self.stop();
                }
            }
            FromProgram::Seek { position } => {
                if position.is_finite() && self.is_live(run) {
                    (self.sink)(MiniPlayerEvent::Seek {
                        position: position.max(0.0),
                    });
                }
            }
            FromProgram::Moved { x, y } => self.remember(Place { x, y }),
            FromProgram::Unknown => {}
        }
    }

    /// A bar that speaks another protocol: it goes, and is not offered again
    /// until the launcher starts anew, as after exit code 2.
    fn give_up(&self, run: u64) {
        let current = {
            let mut state = self.lock();
            state.gave_up = true;
            state
                .running
                .as_ref()
                .is_some_and(|running| running.run == run)
        };
        if current {
            self.stop();
            (self.sink)(MiniPlayerEvent::Unavailable);
        }
    }

    fn is_live(&self, run: u64) -> bool {
        self.lock()
            .running
            .as_ref()
            .is_some_and(|running| running.run == run && !running.ending)
    }

    fn ended(&self, run: u64, status: Option<ExitStatus>) {
        let code = status.and_then(|status| status.code());
        let shown_code = code.map_or_else(|| "none".to_owned(), |code| code.to_string());
        let mut state = self.lock();
        let current = state
            .running
            .as_ref()
            .is_some_and(|running| running.run == run);
        let asked = !current || state.running.take().is_some_and(|running| running.ending);
        let event = if code.is_some_and(|code| GIVE_UP_CODES.contains(&code)) {
            state.gave_up = true;
            log::warn!(target: "dla::media", "event=mini_player_unavailable run={run} code={shown_code}");
            Some(MiniPlayerEvent::Unavailable)
        } else if asked {
            log::info!(target: "dla::media", "event=mini_player_ended run={run} code={shown_code}");
            None
        } else if code == Some(0) {
            log::info!(target: "dla::media", "event=mini_player_ended run={run} code=0 asked=false");
            Some(MiniPlayerEvent::Ended)
        } else {
            state.crashes += 1;
            log::warn!(
                target: "dla::media",
                "event=mini_player_crashed run={run} code={shown_code} crashes={}",
                state.crashes
            );
            if state.crashes >= MAX_CRASHES {
                state.gave_up = true;
                Some(MiniPlayerEvent::Unavailable)
            } else {
                Some(MiniPlayerEvent::Ended)
            }
        };
        drop(state);
        if let Some(event) = event.filter(|event| current || *event == MiniPlayerEvent::Unavailable)
        {
            (self.sink)(event);
        }
    }

    fn place(&self, state: &mut HostState) -> Option<Place> {
        *state.place.get_or_insert_with(|| {
            std::fs::read(&self.place_file)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<StoredPlayer>(&bytes).ok())
                .and_then(|stored| stored.place)
        })
    }

    fn remember(&self, place: Place) {
        self.lock().place = Some(Some(place));
        let written = serde_json::to_vec_pretty(&StoredPlayer { place: Some(place) })
            .map_err(io::Error::other)
            .and_then(|bytes| write_atomically(&self.place_file, &bytes));
        if let Err(error) = written {
            log::warn!(target: "dla::media", "event=mini_player_place_not_saved error={error}");
        }
    }
}

fn lock_child(child: &Mutex<Child>) -> MutexGuard<'_, Child> {
    child
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A pipe may fill while the program is busy: the lines wait in a short
/// queue of their own, so the launcher never waits on the program.
fn write_lines(stdin: ChildStdin) -> SyncSender<String> {
    let (sender, receiver) = sync_channel::<String>(QUEUED_LINES);
    let spawned = thread::Builder::new()
        .name("dla-miniplayer-in".to_owned())
        .spawn(move || {
            let mut stdin = stdin;
            for line in receiver {
                let written = stdin
                    .write_all(line.as_bytes())
                    .and_then(|()| stdin.write_all(b"\n"))
                    .and_then(|()| stdin.flush());
                if written.is_err() {
                    break;
                }
            }
        });
    if let Err(error) = spawned {
        log::warn!(target: "dla::media", "event=mini_player_writer_failed error={error}");
    }
    sender
}

fn log_stderr(stderr: impl Read + Send + 'static, run: u64) {
    let spawned = thread::Builder::new()
        .name("dla-miniplayer-err".to_owned())
        .spawn(move || {
            let mut input = BufReader::new(stderr);
            let mut buffer = Vec::new();
            let mut logged = 0_usize;
            loop {
                match read_line(&mut input, &mut buffer) {
                    Ok(Line::Text(text)) if logged < MAX_STDERR_LINES => {
                        logged += 1;
                        let text = plain(&text, MAX_STDERR_CHARS);
                        log::info!(target: "dla::media", "event=mini_player_stderr run={run} line={text:?}");
                    }
                    Ok(Line::Text(_) | Line::Skipped) => {}
                    Ok(Line::End) | Err(_) => break,
                }
            }
        });
    if let Err(error) = spawned {
        log::warn!(target: "dla::media", "event=mini_player_stderr_failed error={error}");
    }
}

#[derive(Debug, PartialEq)]
enum Line {
    Text(String),
    Skipped,
    End,
}

/// One line of at most `MAX_LINE_BYTES`, never holding more than that: the
/// rest of a longer line is read past and the line is skipped.
fn read_line(input: &mut impl BufRead, buffer: &mut Vec<u8>) -> io::Result<Line> {
    buffer.clear();
    let mut too_long = false;
    let mut seen = false;
    loop {
        let available = match input.fill_buf() {
            Ok(available) => available,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if available.is_empty() {
            if !seen {
                return Ok(Line::End);
            }
            break;
        }
        seen = true;
        let newline = available.iter().position(|byte| *byte == b'\n');
        let chunk = &available[..newline.unwrap_or(available.len())];
        if !too_long {
            if buffer.len() + chunk.len() > MAX_LINE_BYTES {
                too_long = true;
                buffer.clear();
            } else {
                buffer.extend_from_slice(chunk);
            }
        }
        let used = newline.map_or(available.len(), |index| index + 1);
        input.consume(used);
        if newline.is_some() {
            break;
        }
    }
    if too_long {
        return Ok(Line::Skipped);
    }
    Ok(String::from_utf8(std::mem::take(buffer)).map_or(Line::Skipped, Line::Text))
}

fn plain(text: &str, max: usize) -> String {
    text.chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .take(max)
        .collect()
}

fn text_row(text: Option<String>) -> Option<String> {
    text.map(|text| plain(&text, MAX_TEXT_CHARS))
        .filter(|text| !text.trim().is_empty())
}

fn seconds(value: f64) -> f64 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        0.0
    }
}

/// A waveform peak from 0 to 1, to three places, as the bar draws it.
fn peak(value: f64) -> f64 {
    if value.is_finite() {
        (value.clamp(0.0, 1.0) * 1_000.0).round() / 1_000.0
    } else {
        0.0
    }
}

fn write_atomically(file: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let staged = file.with_extension("tmp");
    std::fs::write(&staged, bytes)?;
    std::fs::rename(&staged, file).inspect_err(|_| {
        let _ = std::fs::remove_file(&staged);
    })
}

fn draw_cover(file: &Path, bytes: &[u8]) -> Result<(), String> {
    let small =
        dla_media::small_square_jpeg(bytes, COVER_EDGE).map_err(|error| error.to_string())?;
    write_atomically(file, &small).map_err(|error| error.to_string())
}

fn remove_other_covers(folder: &Path, kept: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let cover = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("cover-") && name.ends_with(".jpg"));
        if cover && path != kept {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// The program from the trial override, beside the launcher, else on the
/// `PATH`: the deb keeps the launcher under /usr/share and its sidecars in
/// /usr/bin. Offered on Linux only (ADR 0114).
pub fn find_program() -> Option<PathBuf> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    if let Some(chosen) = std::env::var_os(PROGRAM_OVERRIDE)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
    {
        return (chosen.is_absolute() && chosen.is_file()).then_some(chosen);
    }
    let beside_launcher = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf));
    let path = std::env::var_os("PATH");
    beside_launcher
        .into_iter()
        .chain(path.iter().flat_map(std::env::split_paths))
        .map(|folder| folder.join(PROGRAM))
        .find(|program| program.is_file())
}

#[cfg(desktop)]
fn player(app: &AppHandle) -> Option<tauri::State<'_, MiniPlayer>> {
    app.try_state::<MiniPlayer>()
}

/// The page's events, and the launcher back in front when the bar asks.
#[cfg(desktop)]
pub fn page_sink(app: &AppHandle) -> impl Fn(MiniPlayerEvent) + Send + Sync + 'static {
    let app = app.clone();
    move |event| {
        if player(&app).is_some_and(|player| player.gives_back_launcher(&event))
            && let Some(window) = app.get_webview_window("main")
        {
            show_main_window(&window);
        }
        let _ = app.emit_to("main", MINI_PLAYER_EVENT, &event);
    }
}

#[cfg(desktop)]
fn show_main_window(window: &tauri::WebviewWindow) {
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
}

#[cfg(desktop)]
#[tauri::command]
pub fn read_mini_player(app: AppHandle) -> MiniPlayerView {
    player(&app).map_or(
        MiniPlayerView {
            available: false,
            running: false,
        },
        |player| player.view(),
    )
}

#[cfg(desktop)]
#[tauri::command]
pub fn show_mini_player(app: AppHandle, request: ShowMiniPlayerRequest) -> MiniPlayerView {
    let Some(player) = player(&app) else {
        return MiniPlayerView {
            available: false,
            running: false,
        };
    };
    let main = app.get_webview_window("main");
    let first = main.as_ref().and_then(main_window_first_place);
    if player.show(&request.labels, request.accent.as_deref(), first)
        && request.minimize
        && let Some(window) = main.as_ref()
    {
        player.hid_launcher();
        if let Err(error) = window.minimize() {
            player.take_hid_launcher();
            log::warn!(target: "dla::media", "event=mini_player_minimize_failed error={error}");
        } else if !player.view().running && player.take_hid_launcher() {
            // Gone before the window went down: nothing would bring it back.
            show_main_window(window);
        }
    }
    player.view()
}

#[cfg(desktop)]
#[tauri::command]
pub fn hide_mini_player(app: AppHandle) {
    if let Some(player) = player(&app) {
        player.hide();
    }
}

#[cfg(desktop)]
#[tauri::command]
pub fn send_mini_player(app: AppHandle, message: MiniPlayerMessage) {
    if let Some(player) = player(&app) {
        player.send(message);
    }
}

#[cfg(desktop)]
#[tauri::command]
pub async fn send_mini_player_track(
    app: AppHandle,
    state: tauri::State<'_, crate::commands::AppState>,
    track: MiniPlayerTrack,
) -> Result<(), String> {
    let covers = Arc::clone(&state.cover_cache);
    let own_works = Arc::clone(&state.own_works);
    let handle = app.clone();
    crate::commands::blocking_value(move || {
        let Some(player) = player(&handle) else {
            return;
        };
        let held = |source: &CoverSource| match source {
            CoverSource::Thumbnail { url } | CoverSource::Catalog { url } => {
                covers.cached(url).ok().flatten().map(|asset| asset.bytes)
            }
            CoverSource::Own { .. } => None,
        };
        let load = |source: &CoverSource| match source {
            CoverSource::Thumbnail { url } | CoverSource::Catalog { url } => covers
                .load(url)
                .map(|asset| asset.bytes)
                .map_err(|error| error.to_string()),
            CoverSource::Own {
                installation_id,
                artwork_id,
            } => own_works
                .read_artwork(
                    &dla_domain::installation::InstallationId(installation_id.clone()),
                    artwork_id,
                )
                .map_err(|error| error.to_string()),
        };
        let cover = player.cover_file(&track.covers, held, load);
        player.send_track(&track, cover.as_deref());
    })
    .await
}

#[cfg(desktop)]
#[tauri::command]
pub fn watch_main_window_minimized(app: AppHandle, on: bool) {
    let Some(player) = player(&app) else {
        return;
    };
    let handle = app.clone();
    player.watch(on, move || {
        handle
            .get_webview_window("main")
            .and_then(|window| window.is_minimized().ok())
    });
}

/// The first place by the main window's screens, read before it is
/// minimized when the button opens the bar; a minimized window keeps its
/// place on X11.
#[cfg(desktop)]
fn main_window_first_place(window: &tauri::WebviewWindow) -> Option<Place> {
    let main = match (window.outer_position(), window.outer_size()) {
        (Ok(position), Ok(size)) => Some(Area {
            x: position.x,
            y: position.y,
            width: size.width,
            height: size.height,
        }),
        _ => None,
    };
    let screens: Vec<(Area, f64)> = window
        .available_monitors()
        .unwrap_or_default()
        .into_iter()
        .map(|monitor| {
            let area = monitor.work_area();
            (
                Area {
                    x: area.position.x,
                    y: area.position.y,
                    width: area.size.width,
                    height: area.size.height,
                },
                monitor.scale_factor(),
            )
        })
        .collect();
    first_place(main, &screens)
}

/// The bar never outlives the launcher.
#[cfg(desktop)]
pub fn end_on_exit(app: &AppHandle) {
    if let Some(player) = player(app) {
        player.end();
    }
}

#[cfg(mobile)]
#[tauri::command]
pub fn read_mini_player() -> MiniPlayerView {
    MiniPlayerView {
        available: false,
        running: false,
    }
}

#[cfg(mobile)]
#[tauri::command]
pub fn show_mini_player(_request: ShowMiniPlayerRequest) -> MiniPlayerView {
    read_mini_player()
}

#[cfg(mobile)]
#[tauri::command]
pub fn hide_mini_player() {}

#[cfg(mobile)]
#[tauri::command]
pub fn send_mini_player(_message: MiniPlayerMessage) {}

#[cfg(mobile)]
#[tauri::command]
pub fn send_mini_player_track(_track: MiniPlayerTrack) {}

#[cfg(mobile)]
#[tauri::command]
pub fn watch_main_window_minimized(_on: bool) {}

#[cfg(all(test, unix))]
mod tests {
    use std::collections::VecDeque;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};

    use super::*;

    const WAIT: Duration = Duration::from_secs(5);
    const QUIET: Duration = Duration::from_millis(400);
    /// The fake programs are scripts written just before they start: one at a
    /// time, so no other test's child holds a script open while it starts.
    static PROGRAMS: Mutex<()> = Mutex::new(());

    const TINY_PNG: [u8; 73] = [
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x02, 0x08, 0x02, 0x00, 0x00, 0x00, 0xf0,
        0xca, 0xea, 0x34, 0x00, 0x00, 0x00, 0x10, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x38,
        0xa1, 0x11, 0x05, 0x47, 0x0c, 0xc8, 0x1c, 0x00, 0x89, 0x9a, 0x0a, 0x51, 0xce, 0x7c, 0x59,
        0x5e, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    struct Bench {
        folder: tempfile::TempDir,
        player: MiniPlayer,
        events: Receiver<MiniPlayerEvent>,
        _turn: MutexGuard<'static, ()>,
    }

    impl Bench {
        fn new(script: &str) -> Self {
            let turn = PROGRAMS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let folder = tempfile::tempdir().expect("bench folder");
            let program = folder.path().join("dla-miniplayer");
            std::fs::write(
                &program,
                format!("#!/bin/sh\nhere=\"$(dirname \"$0\")\"\necho run >> \"$here/starts\"\n{script}\n"),
            )
            .expect("fake program");
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
                .expect("program mode");
            Self::with_program(folder, Some(program), turn)
        }

        fn with_program(
            folder: tempfile::TempDir,
            program: Option<PathBuf>,
            turn: MutexGuard<'static, ()>,
        ) -> Self {
            let (sender, events) = channel();
            let player = MiniPlayer::new(
                program,
                folder.path().join("preferences/mini-player.json"),
                folder.path().join("cache/mini-player"),
                move |event| {
                    let _ = sender.send(event);
                },
            );
            Self {
                folder,
                player,
                events,
                _turn: turn,
            }
        }

        fn next_event(&self) -> MiniPlayerEvent {
            self.events.recv_timeout(WAIT).expect("an event")
        }

        fn no_event(&self) {
            assert_eq!(
                self.events.recv_timeout(QUIET),
                Err(RecvTimeoutError::Timeout)
            );
        }

        fn wait_for_end(&self) {
            let deadline = Instant::now() + WAIT;
            while self.player.is_running() {
                assert!(Instant::now() < deadline, "the program did not end");
                thread::sleep(EXIT_POLL);
            }
        }

        fn wait_for_file(&self, name: &str, holds: &str) -> String {
            let path = self.folder.path().join(name);
            let deadline = Instant::now() + WAIT;
            loop {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                if text.contains(holds) {
                    return text;
                }
                assert!(
                    Instant::now() < deadline,
                    "{name} never held {holds}: {text}"
                );
                thread::sleep(EXIT_POLL);
            }
        }

        fn starts(&self) -> usize {
            std::fs::read_to_string(self.folder.path().join("starts"))
                .unwrap_or_default()
                .lines()
                .count()
        }
    }

    fn labels() -> MiniPlayerLabels {
        MiniPlayerLabels {
            title: "Mini player".into(),
            previous: "Previous".into(),
            play: "Play".into(),
            pause: "Pause".into(),
            next: "Next".into(),
            restore: "Show DLA Launcher".into(),
            close: "Close\u{7}mini player".into(),
            seek: "Seek".into(),
        }
    }

    const ECHO_UNTIL_QUIT: &str = r#"while IFS= read -r line; do
  printf '%s\n' "$line" >> "$here/stdin.log"
  case "$line" in
    *'"type":"quit"'*) exit 0 ;;
  esac
done"#;

    #[test]
    fn says_hello_answers_presses_skips_bad_lines_and_keeps_the_place() {
        let bench = Bench::new(
            r#"while IFS= read -r line; do
  printf '%s\n' "$line" >> "$here/stdin.log"
  case "$line" in
    *'"type":"hello"'*)
      echo '{"type":"ready","program":"dla-miniplayer","version":"0.2.0","protocol":2,"japaneseFont":true}'
      echo 'not json'
      echo '{"type":"wave"}'
      head -c 20000 /dev/zero | tr '\000' a; echo
      echo '{"type":"command","name":"dance"}'
      echo '{"type":"seek","position":"far"}'
      echo '{"type":"command","name":"playPause"}'
      echo '{"type":"seek","position":12.5}'
      echo '{"type":"moved","x":40,"y":-20}'
      ;;
    *'"type":"quit"'*) exit 0 ;;
  esac
done"#,
        );

        let first = Some(Place { x: 5848, y: 1984 });
        assert!(bench.player.show(&labels(), Some("#FF5C8A"), first));
        assert_eq!(
            bench.next_event(),
            MiniPlayerEvent::Command {
                name: BarCommand::PlayPause
            }
        );
        assert_eq!(bench.next_event(), MiniPlayerEvent::Seek { position: 12.5 });
        let stored = bench.wait_for_file("preferences/mini-player.json", "-20");
        assert_eq!(
            serde_json::from_str::<StoredPlayer>(&stored)
                .expect("stored place")
                .place,
            Some(Place { x: 40, y: -20 })
        );

        bench.player.send(MiniPlayerMessage::Playback {
            playing: true,
            position: f64::NAN,
            duration: Some(-3.0),
        });
        bench.player.send(MiniPlayerMessage::Line {
            japanese: Some("テスト".into()),
            romaji: Some("  ".into()),
            english: Some("A made-up\nline".into()),
        });
        let mut peaks = vec![0.5; WAVEFORM_PEAKS];
        peaks[0] = -1.0;
        peaks[1] = 2.0;
        peaks[2] = f64::NAN;
        peaks[3] = 0.123_456;
        bench
            .player
            .send(MiniPlayerMessage::Waveform { peaks: Some(peaks) });
        bench.player.send(MiniPlayerMessage::Waveform {
            peaks: Some(vec![0.5; WAVEFORM_PEAKS + 1]),
        });
        bench
            .player
            .send(MiniPlayerMessage::Waveform { peaks: None });
        bench.player.send(MiniPlayerMessage::Captions { on: true });
        bench.player.hide();
        bench.wait_for_end();
        bench.no_event();
        let written = bench.wait_for_file("stdin.log", "quit");
        let lines: Vec<&str> = written.lines().collect();
        let waveform = format!(
            r#"{{"type":"waveform","peaks":[0.0,1.0,0.0,0.123{}]}}"#,
            ",0.5".repeat(WAVEFORM_PEAKS - 4)
        );
        assert_eq!(
            lines,
            [
                r##"{"type":"hello","protocol":2,"labels":{"title":"Mini player","previous":"Previous","play":"Play","pause":"Pause","next":"Next","restore":"Show DLA Launcher","close":"Close mini player","seek":"Seek"},"accent":"#ff5c8a","place":{"x":5848,"y":1984}}"##,
                r#"{"type":"playback","playing":true,"position":0.0}"#,
                r#"{"type":"line","japanese":"テスト","english":"A made-up line"}"#,
                waveform.as_str(),
                r#"{"type":"waveform"}"#,
                r#"{"type":"captions","on":true}"#,
                r#"{"type":"quit"}"#,
            ]
        );

        assert!(bench.player.show(&labels(), Some("red"), first));
        let written = bench.wait_for_file("stdin.log", r#""place":{"x":40,"y":-20}"#);
        assert_eq!(
            written
                .lines()
                .filter(|line| line.contains("hello"))
                .count(),
            2
        );
        bench.player.end();
        bench.wait_for_end();
        assert!(
            bench
                .wait_for_file("stdin.log", "quit")
                .ends_with("{\"type\":\"quit\"}\n")
        );
    }

    #[test]
    fn never_starts_a_second_copy() {
        let bench = Bench::new(ECHO_UNTIL_QUIT);

        assert!(bench.player.show(&labels(), None, None));
        assert!(bench.player.show(&labels(), None, None));
        bench.wait_for_file("stdin.log", "hello");

        assert_eq!(bench.starts(), 1);
        assert!(bench.player.view().running);
        bench.player.hide();
        bench.wait_for_end();
        assert_eq!(bench.starts(), 1);
    }

    #[test]
    fn restore_quits_the_bar_after_telling_the_page() {
        let bench = Bench::new(
            r#"read -r line
echo '{"type":"command","name":"restore"}'
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$here/stdin.log"
done"#,
        );

        assert!(bench.player.show(&labels(), None, None));

        assert_eq!(
            bench.next_event(),
            MiniPlayerEvent::Command {
                name: BarCommand::Restore
            }
        );
        bench.wait_for_end();
        bench.no_event();
        assert_eq!(
            bench.wait_for_file("stdin.log", "quit").trim(),
            r#"{"type":"quit"}"#
        );
        assert!(bench.player.view().available);
    }

    #[test]
    fn close_ends_the_bar_without_counting_as_a_crash() {
        let bench = Bench::new(
            r#"read -r line
echo '{"type":"command","name":"close"}'
exit 0"#,
        );

        assert!(bench.player.show(&labels(), None, None));

        assert_eq!(
            bench.next_event(),
            MiniPlayerEvent::Command {
                name: BarCommand::Close
            }
        );
        bench.wait_for_end();
        bench.no_event();
        assert!(bench.player.show(&labels(), None, None));
        assert_eq!(
            bench.next_event(),
            MiniPlayerEvent::Command {
                name: BarCommand::Close
            }
        );
        bench.wait_for_end();
        assert_eq!(bench.starts(), 2);
    }

    #[test]
    fn a_bar_that_goes_by_itself_gives_back_the_launcher_its_button_hid() {
        let bench = Bench::new("read -r line\nexit 1");
        let restore = MiniPlayerEvent::Command {
            name: BarCommand::Restore,
        };
        let close = MiniPlayerEvent::Command {
            name: BarCommand::Close,
        };

        assert!(bench.player.show(&labels(), None, None));
        bench.player.hid_launcher();
        let ended = bench.next_event();
        assert_eq!(ended, MiniPlayerEvent::Ended);
        assert!(bench.player.gives_back_launcher(&ended));
        assert!(!bench.player.gives_back_launcher(&ended));

        bench.player.hid_launcher();
        assert!(!bench.player.gives_back_launcher(&close));
        assert!(
            bench
                .player
                .gives_back_launcher(&MiniPlayerEvent::Unavailable)
        );

        bench.player.hid_launcher();
        assert!(
            !bench
                .player
                .gives_back_launcher(&MiniPlayerEvent::Minimized { minimized: false })
        );
        assert!(!bench.player.gives_back_launcher(&MiniPlayerEvent::Ended));

        bench.player.hid_launcher();
        bench.player.hide();
        assert!(
            !bench
                .player
                .gives_back_launcher(&MiniPlayerEvent::Unavailable)
        );
        assert!(bench.player.gives_back_launcher(&restore));
        assert!(!bench.player.gives_back_launcher(&MiniPlayerEvent::Ended));
    }

    #[test]
    fn a_crash_ends_the_bar_and_the_third_makes_it_unavailable() {
        let bench = Bench::new("exit 1");

        for _ in 0..2 {
            assert!(bench.player.show(&labels(), None, None));
            assert_eq!(bench.next_event(), MiniPlayerEvent::Ended);
            bench.wait_for_end();
            assert!(bench.player.view().available);
        }
        assert!(bench.player.show(&labels(), None, None));
        assert_eq!(bench.next_event(), MiniPlayerEvent::Unavailable);
        bench.wait_for_end();

        assert!(!bench.player.view().available);
        assert!(!bench.player.show(&labels(), None, None));
        assert_eq!(bench.starts(), 3);
    }

    #[test]
    fn exit_three_makes_it_unavailable_for_the_session() {
        let bench = Bench::new("read -r line\nexit 3");

        assert!(bench.player.show(&labels(), None, None));
        assert_eq!(bench.next_event(), MiniPlayerEvent::Unavailable);
        bench.wait_for_end();

        assert!(!bench.player.view().available);
        assert!(!bench.player.show(&labels(), None, None));
        bench.no_event();
        assert_eq!(bench.starts(), 1);
    }

    #[test]
    fn a_bar_of_another_protocol_is_unavailable_for_the_session() {
        let bench = Bench::new(
            r#"read -r line
echo '{"type":"ready","program":"dla-miniplayer","version":"0.1.0","protocol":1,"japaneseFont":true}'
read -r line
exit 0"#,
        );

        assert!(bench.player.show(&labels(), None, None));
        assert_eq!(bench.next_event(), MiniPlayerEvent::Unavailable);
        bench.wait_for_end();
        bench.no_event();
        assert!(!bench.player.view().available);
        assert!(!bench.player.show(&labels(), None, None));
        assert_eq!(bench.starts(), 1);
    }

    #[test]
    fn takes_only_an_accent_of_six_hex_digits() {
        assert_eq!(accent_colour(Some("#A1b2C3")).as_deref(), Some("#a1b2c3"));
        for refused in [
            None,
            Some(""),
            Some("#fff"),
            Some("a1b2c3"),
            Some("#a1b2c3d4"),
            Some("#a1b2cg"),
            Some("oklch(72% 0.2 350)"),
        ] {
            assert_eq!(accent_colour(refused), None, "{refused:?}");
        }
    }

    #[test]
    fn a_missing_program_is_unavailable() {
        let turn = PROGRAMS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let folder = tempfile::tempdir().expect("bench folder");
        let missing = folder.path().join("dla-miniplayer");
        let bench = Bench::with_program(folder, Some(missing), turn);

        assert!(bench.player.view().available);
        assert!(!bench.player.show(&labels(), None, None));
        assert_eq!(bench.next_event(), MiniPlayerEvent::Unavailable);
        assert!(!bench.player.view().available);
    }

    #[test]
    fn no_program_is_never_offered() {
        let bench = Bench::with_program(
            tempfile::tempdir().expect("bench folder"),
            None,
            PROGRAMS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );

        assert!(!bench.player.view().available);
        assert!(!bench.player.show(&labels(), None, None));
        bench.no_event();
    }

    #[test]
    fn tells_each_minimize_and_restore_after_the_first_look() {
        let bench = Bench::with_program(
            tempfile::tempdir().expect("bench folder"),
            None,
            PROGRAMS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
        let looks = Arc::new(Mutex::new(VecDeque::from([
            Some(true),
            None,
            Some(true),
            Some(false),
            Some(false),
            Some(true),
        ])));
        let seen = Arc::clone(&looks);

        bench.player.watch(true, move || {
            let mut looks = seen.lock().expect("looks");
            if looks.len() > 1 {
                looks.pop_front().flatten()
            } else {
                looks.front().copied().flatten()
            }
        });
        bench.player.watch(true, || Some(false));

        assert_eq!(
            bench.next_event(),
            MiniPlayerEvent::Minimized { minimized: false }
        );
        assert_eq!(
            bench.next_event(),
            MiniPlayerEvent::Minimized { minimized: true }
        );
        bench.player.watch(false, || None);
        bench.no_event();
    }

    /// Stands for the cover cache's check of the source: only the catalog's
    /// own `https` addresses are read.
    fn read_like_the_cover_cache(
        source: &CoverSource,
        pictures: &[(&str, &[u8])],
    ) -> Result<Vec<u8>, String> {
        match source {
            CoverSource::Thumbnail { url } | CoverSource::Catalog { url }
                if url.starts_with("https://img.dlsite.jp/")
                    || url.starts_with("https://img.dlsitearchive.com/") =>
            {
                pictures
                    .iter()
                    .find(|(address, _)| address == url)
                    .map(|(_, bytes)| bytes.to_vec())
                    .ok_or_else(|| "the artwork was not found".to_owned())
            }
            CoverSource::Thumbnail { .. } | CoverSource::Catalog { .. } => {
                Err("the artwork source is not allowed".into())
            }
            CoverSource::Own { artwork_id, .. } if artwork_id == "artwork-1" => {
                Ok(TINY_PNG.to_vec())
            }
            CoverSource::Own { .. } => Err("the artwork was not found".into()),
        }
    }

    fn page_address(form: &str, source: &str) -> CoverSource {
        let encoded: String = source
            .bytes()
            .map(|byte| match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    char::from(byte).to_string()
                }
                _ => format!("%{byte:02X}"),
            })
            .collect();
        CoverSource::Catalog {
            url: format!("{form}{encoded}"),
        }
    }

    #[test]
    fn draws_the_cover_from_the_address_the_page_has_on_each_runtime() {
        let bench = Bench::with_program(
            tempfile::tempdir().expect("bench folder"),
            None,
            PROGRAMS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
        let main = "https://img.dlsite.jp/modpub/images2/work/doujin/RJ00000101_img_main.png";
        let pictures: [(&str, &[u8]); 1] = [(main, &TINY_PNG)];

        for form in [
            "http://dla-cover.localhost/",
            "https://dla-cover.localhost/",
            "dla-cover://localhost/",
        ] {
            let _ = std::fs::remove_dir_all(&bench.player.inner.cover_folder);
            let loads = std::cell::Cell::new(0);
            let drawn = bench
                .player
                .cover_file(&[page_address(form, main)], none_held, |source| {
                    loads.set(loads.get() + 1);
                    read_like_the_cover_cache(source, &pictures)
                })
                .unwrap_or_else(|| panic!("a cover from {form}"));
            assert!(
                std::fs::read(&drawn)
                    .expect("cover")
                    .starts_with(&[0xff, 0xd8])
            );
            assert_eq!(loads.get(), 1, "{form}");
        }
    }

    fn none_held(_: &CoverSource) -> Option<Vec<u8>> {
        None
    }

    fn cover_bench() -> Bench {
        Bench::with_program(
            tempfile::tempdir().expect("bench folder"),
            None,
            PROGRAMS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        )
    }

    const ARCHIVE: &str = "https://img.dlsitearchive.com";
    const SHOP: &str = "https://img.dlsite.jp";

    /// A work's pictures as the catalog has them: two resized thumbnails and
    /// three small ones on the archive's host, the same five on the shop's,
    /// and two main pictures. A made-up work.
    fn thumbnail_addresses() -> Vec<String> {
        [ARCHIVE, SHOP]
            .iter()
            .flat_map(|host| {
                [
                    "resize/images2/work/RJ00000101_img_main_240x240.jpg",
                    "resize/images2/work/RJ00000101_img_main_300x300.jpg",
                    "modpub/images2/work/RJ00000101_img_sam.jpg",
                    "modpub/images2/work/RJ00000101_img_sam_mini.jpg",
                    "modpub/images2/work/RJ00000101_img_smp.jpg",
                ]
                .map(|path| format!("{host}/{path}"))
            })
            .collect()
    }

    fn main_addresses() -> Vec<String> {
        [ARCHIVE, SHOP]
            .map(|host| format!("{host}/modpub/images2/work/RJ00000101_img_main.jpg"))
            .to_vec()
    }

    fn own_cover() -> CoverSource {
        CoverSource::Own {
            installation_id: "installation-1".into(),
            artwork_id: "artwork-1".into(),
        }
    }

    fn work_covers(own: bool) -> Vec<CoverSource> {
        let page = |url: &String| match page_address("http://dla-cover.localhost/", url) {
            CoverSource::Catalog { url } => url,
            _ => unreachable!(),
        };
        let thumbnails = thumbnail_addresses();
        let mains = main_addresses();
        thumbnails
            .iter()
            .map(|url| CoverSource::Thumbnail { url: page(url) })
            .chain(
                mains
                    .iter()
                    .map(|url| CoverSource::Catalog { url: page(url) }),
            )
            .chain(own.then(own_cover))
            .collect()
    }

    /// Looks for the cover with `on_hosts` answering requests and `in_cache`
    /// held already; gives the file and the addresses asked for.
    fn look_for_cover(
        bench: &Bench,
        sources: &[CoverSource],
        on_hosts: &[&str],
        in_cache: &[&str],
    ) -> (Option<PathBuf>, Vec<String>) {
        let on_hosts: Vec<(&str, &[u8])> =
            on_hosts.iter().map(|url| (*url, &TINY_PNG[..])).collect();
        let asked = std::cell::RefCell::new(Vec::new());
        let file = bench.player.cover_file(
            sources,
            |source| match source {
                CoverSource::Thumbnail { url } | CoverSource::Catalog { url } => {
                    in_cache.contains(&url.as_str()).then(|| TINY_PNG.to_vec())
                }
                CoverSource::Own { .. } => None,
            },
            |source| {
                asked.borrow_mut().push(match source {
                    CoverSource::Thumbnail { url } | CoverSource::Catalog { url } => url.clone(),
                    CoverSource::Own { artwork_id, .. } => artwork_id.clone(),
                });
                read_like_the_cover_cache(source, &on_hosts)
            },
        );
        (file, asked.into_inner())
    }

    fn drawn_from(bench: &Bench, source: CoverSource) -> Option<PathBuf> {
        Some(bench.player.cover_path(&source))
    }

    #[test]
    fn walks_the_thumbnails_past_the_ones_that_are_gone_before_any_main_picture() {
        let bench = cover_bench();
        let thumbnails = thumbnail_addresses();
        let mains = main_addresses();
        let sources = work_covers(true);

        let (file, asked) = look_for_cover(
            &bench,
            &sources,
            &[&thumbnails[2], &thumbnails[7], &mains[0]],
            &[&mains[0], &mains[1]],
        );

        let third = CoverSource::Thumbnail {
            url: thumbnails[2].clone(),
        };
        assert_eq!(file, drawn_from(&bench, third), "not the main one at hand");
        assert_eq!(asked, thumbnails[..3]);
        assert!(
            std::fs::read(file.as_ref().expect("cover"))
                .expect("cover file")
                .starts_with(&[0xff, 0xd8])
        );

        let (again, asked) = look_for_cover(&bench, &sources, &[], &[]);
        assert_eq!(again, file, "the next track of the album asks nothing");
        assert!(asked.is_empty());
    }

    #[test]
    fn takes_a_thumbnail_the_cache_holds_without_a_request() {
        let bench = cover_bench();
        let thumbnails = thumbnail_addresses();

        let (file, asked) = look_for_cover(
            &bench,
            &work_covers(true),
            &[&thumbnails[0]],
            &[&thumbnails[7], &thumbnails[8]],
        );

        let held = CoverSource::Thumbnail {
            url: thumbnails[7].clone(),
        };
        assert_eq!(file, drawn_from(&bench, held));
        assert!(asked.is_empty(), "{asked:?}");
    }

    #[test]
    fn falls_to_the_main_picture_and_then_the_own_cover_when_no_thumbnail_is_there() {
        let bench = cover_bench();
        let thumbnails = thumbnail_addresses();
        let mains = main_addresses();
        let sources = work_covers(true);

        let (file, asked) = look_for_cover(&bench, &sources, &[], &[&mains[1]]);
        let main = CoverSource::Catalog {
            url: mains[1].clone(),
        };
        assert_eq!(file, drawn_from(&bench, main));
        assert_eq!(asked, thumbnails, "the main picture at hand costs nothing");
        let (_, asked) = look_for_cover(&bench, &sources, &[], &[]);
        assert!(asked.is_empty(), "nor do the album's next tracks");

        let bench = cover_bench_after(bench);
        let (file, asked) = look_for_cover(&bench, &sources, &[], &[]);
        assert_eq!(file, drawn_from(&bench, own_cover()));
        assert_eq!(asked.len(), 13);
        assert_eq!(asked.last().map(String::as_str), Some("artwork-1"));

        let bench = cover_bench_after(bench);
        let (file, asked) = look_for_cover(&bench, &work_covers(false), &[], &[]);
        assert_eq!(file, None);
        assert_eq!(asked.len(), 12);
        assert_eq!(look_for_cover(&bench, &[], &[], &[]), (None, Vec::new()));
    }

    /// A fresh bench; the old one gives its turn back first.
    fn cover_bench_after(bench: Bench) -> Bench {
        drop(bench);
        cover_bench()
    }

    #[test]
    fn once_the_time_is_up_only_pictures_at_hand_count() {
        let bench = cover_bench();
        let main = CoverSource::Catalog {
            url: main_addresses()[1].clone(),
        };
        let look = |held_main: bool| {
            let mut search = CoverSearch::default();
            let found = bench.player.search_cover(
                &work_covers(true),
                Duration::ZERO,
                &mut search,
                |source| (held_main && *source == main).then(|| TINY_PNG.to_vec()),
                |source| read_like_the_cover_cache(source, &[]),
            );
            (found.map(|(kind, _)| kind), search.requests)
        };
        assert_eq!(look(false), (Some(CoverKind::Own), 1));
        assert_eq!(look(true), (Some(CoverKind::Catalog), 0));
    }

    #[test]
    fn a_long_list_of_gone_thumbnails_still_reaches_the_main_picture() {
        let bench = cover_bench();
        let main = &main_addresses()[1];
        let sources: Vec<CoverSource> = (0..40)
            .map(|index| CoverSource::Thumbnail {
                url: format!("{SHOP}/gone-{index}.jpg"),
            })
            .chain([CoverSource::Catalog { url: main.clone() }])
            .collect();

        let (file, asked) = look_for_cover(&bench, &sources, &[main], &[]);

        assert_eq!(
            file,
            drawn_from(&bench, CoverSource::Catalog { url: main.clone() })
        );
        assert_eq!(asked.len(), COVER_REQUESTS + 1);
    }

    #[test]
    fn a_picture_that_cannot_be_drawn_or_named_gives_way_and_the_file_changes_with_the_work() {
        let bench = cover_bench();
        let good = format!("{SHOP}/good.png");
        let sources = [
            CoverSource::Thumbnail {
                url: "http://dla-cover.localhost/x/y".into(),
            },
            CoverSource::Thumbnail {
                url: format!("{SHOP}/held-broken.png"),
            },
            CoverSource::Thumbnail {
                url: "https://elsewhere.example/picture.jpg".into(),
            },
            CoverSource::Thumbnail { url: good.clone() },
        ];
        let loads = std::cell::Cell::new(0);
        let drawn = bench
            .player
            .cover_file(
                &sources,
                |source| (source == &sources[1]).then(|| b"no picture".to_vec()),
                |source| {
                    loads.set(loads.get() + 1);
                    read_like_the_cover_cache(source, &[(&good, &TINY_PNG)])
                },
            )
            .expect("the last picture");
        assert_eq!(loads.get(), 2, "the broken one is not asked for again");

        let (other, _) = look_for_cover(&bench, &[own_cover()], &[], &[]);
        assert_ne!(other.as_ref(), Some(&drawn));
        assert!(!drawn.exists());
        assert!(other.expect("the own cover").exists());
    }

    /// Whether the bar, `height` logical pixels high with its bottom edge
    /// where the first place puts it, lies wholly inside `area`.
    fn bar_inside(place: Place, area: Area, scale: f64, height: f64) -> bool {
        let physical = |length: f64| (length * scale).round() as i64;
        let bottom = i64::from(place.y) + physical(BAR_HEIGHT);
        let left = i64::from(place.x);
        let top = bottom - physical(height);
        left >= i64::from(area.x)
            && left + physical(BAR_WIDTH) <= i64::from(area.x) + i64::from(area.width)
            && top >= i64::from(area.y)
            && bottom <= i64::from(area.y) + i64::from(area.height)
    }

    #[test]
    fn opens_first_at_the_bottom_right_of_the_screen_the_launcher_is_on() {
        let laptop = Area {
            x: 0,
            y: 64,
            width: 2880,
            height: 1736,
        };
        let big = Area {
            x: 2880,
            y: 64,
            width: 3840,
            height: 2096,
        };
        let on_big = Area {
            x: 3200,
            y: 200,
            width: 2400,
            height: 1600,
        };
        let on_laptop = Area {
            x: 300,
            y: 200,
            width: 1600,
            height: 1200,
        };

        assert_eq!(
            first_place(Some(on_big), &[(laptop, 2.0), (big, 2.0)]),
            Some(Place { x: 5748, y: 1940 })
        );
        assert_eq!(
            first_place(Some(on_big), &[(laptop, 2.0), (big, 1.0)]),
            Some(Place { x: 6234, y: 2050 })
        );
        assert_eq!(
            first_place(Some(on_laptop), &[(laptop, 2.0), (big, 2.0)]),
            Some(Place { x: 1908, y: 1580 })
        );
        for (screen, scale) in [(big, 2.0), (big, 1.0), (laptop, 2.0), (laptop, 1.0)] {
            let place = first_place(None, &[(screen, scale)]).expect("a place");
            assert!(bar_inside(place, screen, scale, BAR_HEIGHT), "{scale}");
            assert!(bar_inside(place, screen, scale, 211.0), "grown, {scale}");
        }
        let away = Area {
            x: -9000,
            y: -9000,
            width: 100,
            height: 100,
        };
        assert_eq!(
            first_place(Some(away), &[(laptop, 2.0), (big, 2.0)]),
            Some(Place { x: 1908, y: 1580 })
        );
        assert_eq!(
            first_place(None, &[(big, f64::NAN)]),
            Some(Place { x: 6234, y: 2050 })
        );
        assert_eq!(first_place(Some(on_big), &[]), None);
    }

    #[test]
    fn a_low_or_narrow_work_area_never_puts_the_bar_above_or_left_of_it() {
        for scale in [1.0, 2.0] {
            let physical = |length: f64| (length * scale).round() as i32;
            let holds_it_grown = Area {
                x: 0,
                y: 32,
                width: physical(1280.0) as u32,
                height: physical(211.0 + 16.0) as u32,
            };
            let place = first_place(None, &[(holds_it_grown, scale)]).expect("a place");
            assert!(bar_inside(place, holds_it_grown, scale, 211.0), "{scale}");

            let low = Area {
                height: physical(180.0) as u32,
                ..holds_it_grown
            };
            let place = first_place(None, &[(low, scale)]).expect("a place");
            assert!(bar_inside(place, low, scale, BAR_HEIGHT), "{scale}");
            assert!(!bar_inside(place, low, scale, 211.0), "{scale}");

            let lower_than_the_bar = Area {
                height: physical(80.0) as u32,
                ..holds_it_grown
            };
            assert_eq!(
                first_place(None, &[(lower_than_the_bar, scale)]),
                Some(Place {
                    x: physical(1280.0 - 16.0 - BAR_WIDTH),
                    y: 32
                })
            );
        }
        let narrow = Area {
            x: 100,
            y: 0,
            width: 300,
            height: 100,
        };
        assert_eq!(
            first_place(None, &[(narrow, 1.0)]),
            Some(Place { x: 100, y: 0 })
        );
    }

    #[test]
    fn reads_lines_up_to_the_limit_and_skips_longer_or_broken_ones() {
        let mut input = Vec::new();
        input.extend(std::iter::repeat_n(b'a', MAX_LINE_BYTES + 1));
        input.extend_from_slice(b"\n{\"type\":\"seek\",\"position\":1}\r\n\xff\xfe\n");
        input.extend(std::iter::repeat_n(b'b', MAX_LINE_BYTES));
        let mut reader = io::BufReader::with_capacity(1024, input.as_slice());
        let mut buffer = Vec::new();

        let mut lines = Vec::new();
        loop {
            match read_line(&mut reader, &mut buffer).expect("line") {
                Line::End => break,
                line => lines.push(line),
            }
        }

        assert_eq!(
            lines,
            [
                Line::Skipped,
                Line::Text("{\"type\":\"seek\",\"position\":1}\r".into()),
                Line::Skipped,
                Line::Text("b".repeat(MAX_LINE_BYTES)),
            ]
        );
    }
}
