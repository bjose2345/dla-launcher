//! A game whose window is gone but whose process stays.
//!
//! Some games under Wine never end once their window closes: the process
//! waits for ever on its way out. A WOLF RPG Editor game with a MIDI library
//! was seen so, its main thread asleep on a lock nobody released. The
//! launcher would show the game as running until Stop. A game that has had
//! a window, has none now, and whose processes use no processor time for a
//! while, is taken as ended.

use std::time::Duration;

/// How long the window must be gone, with the processes idle.
const GONE_FOR: Duration = Duration::from_secs(6);
/// Processor time, in clock ticks, that still counts as idle over that time.
const IDLE_TICKS: u64 = 10;

#[derive(Default)]
struct Closed {
    had_window: bool,
    gone: Option<Gone>,
}

struct Gone {
    since: Duration,
    ticks: u64,
}

impl Closed {
    /// `now` counts from any fixed start. True once the game has ended in
    /// all but name. A game without a window that still works, such as one
    /// between its first window and its second, starts the wait over.
    fn observe(&mut self, now: Duration, has_window: bool, ticks: u64) -> bool {
        if has_window {
            self.had_window = true;
            self.gone = None;
            return false;
        }
        if !self.had_window {
            return false;
        }
        match &self.gone {
            Some(gone) if ticks.saturating_sub(gone.ticks) <= IDLE_TICKS => {
                now.saturating_sub(gone.since) >= GONE_FOR
            }
            _ => {
                self.gone = Some(Gone { since: now, ticks });
                false
            }
        }
    }
}

/// One line of `/proc/<pid>/stat`: the parent, and the processor time used.
/// The program's name stands in brackets and may itself hold brackets and
/// spaces, so the fields are counted from the last closing one.
fn parse_stat(stat: &str) -> Option<(u32, u64)> {
    let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    let parent = fields.get(1)?.parse().ok()?;
    let user: u64 = fields.get(11)?.parse().ok()?;
    let system: u64 = fields.get(12)?.parse().ok()?;
    Some((parent, user + system))
}

/// `root` and every process it started, directly or not.
fn family(root: u32, parents: &[(u32, u32)]) -> Vec<u32> {
    let mut family = vec![root];
    let mut next = 0;
    while let Some(&parent) = family.get(next) {
        for &(process, of) in parents {
            if of == parent && !family.contains(&process) {
                family.push(process);
            }
        }
        next += 1;
    }
    family
}

#[cfg(target_os = "linux")]
pub(crate) use linux::ClosedGameWatch;

#[cfg(target_os = "linux")]
mod linux {
    use std::{
        fs,
        time::{Duration, Instant},
    };

    use x11rb::{
        connection::Connection,
        protocol::xproto::{AtomEnum, ConnectionExt},
        rust_connection::RustConnection,
    };

    use super::{Closed, family, parse_stat};

    const LOOK_EVERY: Duration = Duration::from_secs(1);

    /// Watches a game the launcher started through Wine. Wine gives each
    /// window the id of the process that owns it, so the windows of the
    /// game are the ones owned by its processes.
    pub(crate) struct ClosedGameWatch {
        game: u32,
        started: Instant,
        looked: Option<Instant>,
        state: Closed,
        windows: Option<Windows>,
    }

    impl ClosedGameWatch {
        pub fn new(game: u32) -> Self {
            Self {
                game,
                started: Instant::now(),
                looked: None,
                state: Closed::default(),
                windows: Windows::open(),
            }
        }

        /// True once the game's window has been gone for a while with its
        /// processes idle. Where the windows cannot be asked for, as on a
        /// display that is not X11, it never is.
        pub fn gone(&mut self) -> bool {
            if self
                .looked
                .is_some_and(|looked| looked.elapsed() < LOOK_EVERY)
            {
                return false;
            }
            self.looked = Some(Instant::now());
            let Some(owners) = self.windows.as_ref().and_then(Windows::owners) else {
                return false;
            };
            let processes = processes();
            let family = self.family(&processes);
            let has_window = owners.iter().any(|owner| family.contains(owner));
            let ticks = processes
                .iter()
                .filter(|process| family.contains(&process.id))
                .map(|process| process.ticks)
                .sum();
            self.state
                .observe(self.started.elapsed(), has_window, ticks)
        }

        /// Ends the processes the game started; the game itself is ended by
        /// whoever holds it.
        pub fn end_started(&self) {
            let processes = processes();
            for process in self.family(&processes) {
                if process != self.game
                    && let Ok(process) = libc::pid_t::try_from(process)
                {
                    // SAFETY: a plain signal to a process id; one that has
                    // already left is no failure.
                    unsafe {
                        libc::kill(process, libc::SIGKILL);
                    }
                }
            }
        }

        fn family(&self, processes: &[Process]) -> Vec<u32> {
            let parents: Vec<(u32, u32)> = processes
                .iter()
                .map(|process| (process.id, process.parent))
                .collect();
            family(self.game, &parents)
        }
    }

    struct Process {
        id: u32,
        parent: u32,
        ticks: u64,
    }

    fn processes() -> Vec<Process> {
        let Ok(entries) = fs::read_dir("/proc") else {
            return Vec::new();
        };
        entries
            .filter_map(|entry| {
                let entry = entry.ok()?;
                let id: u32 = entry.file_name().to_str()?.parse().ok()?;
                let stat = fs::read_to_string(entry.path().join("stat")).ok()?;
                let (parent, ticks) = parse_stat(&stat)?;
                Some(Process { id, parent, ticks })
            })
            .collect()
    }

    /// The windows the window manager keeps, shown or minimised, by the
    /// process that owns each.
    struct Windows {
        connection: RustConnection,
        root: u32,
        client_list: u32,
        owner: u32,
    }

    impl Windows {
        fn open() -> Option<Self> {
            let (connection, screen) = x11rb::connect(None).ok()?;
            let root = connection.setup().roots.get(screen)?.root;
            let atom = |name: &[u8]| -> Option<u32> {
                Some(connection.intern_atom(false, name).ok()?.reply().ok()?.atom)
            };
            let client_list = atom(b"_NET_CLIENT_LIST")?;
            let owner = atom(b"_NET_WM_PID")?;
            Some(Self {
                connection,
                root,
                client_list,
                owner,
            })
        }

        /// None when the window manager keeps no such list or the display
        /// does not answer: nothing can be told then.
        fn owners(&self) -> Option<Vec<u32>> {
            let list = self
                .connection
                .get_property(
                    false,
                    self.root,
                    self.client_list,
                    AtomEnum::WINDOW,
                    0,
                    u32::MAX,
                )
                .ok()?
                .reply()
                .ok()?;
            let windows: Vec<u32> = list.value32()?.collect();
            Some(
                windows
                    .into_iter()
                    .filter_map(|window| {
                        self.connection
                            .get_property(false, window, self.owner, AtomEnum::CARDINAL, 0, 1)
                            .ok()?
                            .reply()
                            .ok()?
                            .value32()?
                            .next()
                    })
                    .collect(),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seconds(count: u64) -> Duration {
        Duration::from_secs(count)
    }

    #[test]
    fn a_game_that_never_had_a_window_is_left_alone() {
        let mut closed = Closed::default();
        assert!(!closed.observe(seconds(0), false, 0));
        assert!(!closed.observe(seconds(60), false, 0));
    }

    #[test]
    fn a_window_gone_with_the_processes_idle_ends_the_game_after_a_while() {
        let mut closed = Closed::default();
        assert!(!closed.observe(seconds(0), true, 100));
        assert!(!closed.observe(seconds(2), false, 500));
        assert!(!closed.observe(seconds(6), false, 503));
        assert!(closed.observe(seconds(8), false, 505));
    }

    #[test]
    fn a_game_still_working_without_a_window_starts_the_wait_over() {
        let mut closed = Closed::default();
        assert!(!closed.observe(seconds(0), true, 0));
        assert!(!closed.observe(seconds(2), false, 100));
        assert!(!closed.observe(seconds(9), false, 400));
        assert!(!closed.observe(seconds(12), false, 401));
        assert!(closed.observe(seconds(15), false, 402));
    }

    #[test]
    fn a_window_that_comes_back_starts_the_wait_over() {
        let mut closed = Closed::default();
        assert!(!closed.observe(seconds(0), true, 0));
        assert!(!closed.observe(seconds(2), false, 0));
        assert!(!closed.observe(seconds(9), true, 0));
        assert!(!closed.observe(seconds(11), false, 0));
        assert!(!closed.observe(seconds(16), false, 0));
        assert!(closed.observe(seconds(17), false, 0));
    }

    #[test]
    fn the_stat_line_is_read_past_a_name_with_brackets_and_spaces() {
        let stat =
            "4242 (Game (v2) .exe) S 77 4242 4242 0 -1 4194304 10 0 0 0 31 9 0 0 20 0 10 0 1 2 3";
        assert_eq!(parse_stat(stat), Some((77, 40)));
        assert_eq!(parse_stat("not a stat line"), None);
    }

    #[test]
    fn the_family_is_the_game_and_everything_it_started() {
        let parents = [(10, 1), (20, 10), (21, 10), (30, 20), (40, 2), (50, 40)];
        let mut found = family(10, &parents);
        found.sort_unstable();
        assert_eq!(found, [10, 20, 21, 30]);
    }
}
