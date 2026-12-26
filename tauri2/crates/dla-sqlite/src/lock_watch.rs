use std::{
    fmt,
    panic::Location,
    sync::{Mutex, PoisonError, TryLockError},
    time::{Duration, Instant},
};

const SLOW: Duration = Duration::from_secs(1);
const QUIET: Duration = Duration::from_secs(5);

type Caller = &'static Location<'static>;

/// One use of the Library's connection that waited for it, or kept it from
/// others, for longer than it should.
#[derive(Clone, Copy, Debug)]
pub struct SlowLibraryLock {
    caller: Caller,
    took: Duration,
    wait: Option<Wait>,
    skipped: u32,
}

#[derive(Clone, Copy, Debug)]
struct Wait {
    /// Who held the connection when the wait began, and for how long by then.
    holder: Option<(Caller, Duration)>,
    /// How many uses had the connection from then until the wait was over.
    served: u64,
}

impl fmt::Display for SlowLibraryLock {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let event = if self.wait.is_some() {
            "library_lock_wait_slow"
        } else {
            "library_lock_hold_slow"
        };
        write!(
            formatter,
            "event={event} took_ms={} caller={}",
            self.took.as_millis(),
            Place(self.caller)
        )?;
        if let Some(wait) = self.wait {
            match wait.holder {
                Some((holder, held)) => write!(
                    formatter,
                    " holder={} holder_held_ms={}",
                    Place(holder),
                    held.as_millis()
                )?,
                None => formatter.write_str(" holder=unknown")?,
            }
            write!(formatter, " served_before={}", wait.served)?;
        }
        write!(formatter, " skipped={}", self.skipped)
    }
}

/// The file's name and line: the rest of the path is the build machine's.
struct Place(Caller);

impl fmt::Display for Place {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let file = self.0.file();
        let name = file.rsplit(['/', '\\']).next().unwrap_or(file);
        write!(formatter, "{name}:{}", self.0.line())
    }
}

/// Lets one line through every `QUIET`, and at once any that took at least
/// twice as long as the last one let through.
#[derive(Default)]
struct Limit {
    last: Option<(Instant, Duration)>,
    skipped: u32,
}

impl Limit {
    /// How many were skipped since the last line, when this one is let through.
    fn pass(&mut self, now: Instant, took: Duration) -> Option<u32> {
        if self.last.is_some_and(|(at, last)| {
            now.saturating_duration_since(at) < QUIET && took < last.saturating_mul(2)
        }) {
            self.skipped = self.skipped.saturating_add(1);
            return None;
        }
        self.last = Some((now, took));
        Some(std::mem::take(&mut self.skipped))
    }
}

#[derive(Clone, Copy, Default)]
struct Holding {
    holder: Option<(Caller, Instant)>,
    turn: u64,
}

type Report = Box<dyn Fn(&SlowLibraryLock) + Send + Sync>;

pub(crate) struct LockWatch {
    slow: Duration,
    holding: Mutex<Holding>,
    waits: Mutex<Limit>,
    holds: Mutex<Limit>,
    report: Option<Report>,
}

impl Default for LockWatch {
    fn default() -> Self {
        Self {
            slow: SLOW,
            holding: Mutex::default(),
            waits: Mutex::default(),
            holds: Mutex::default(),
            report: None,
        }
    }
}

impl LockWatch {
    pub fn reporting(report: impl Fn(&SlowLibraryLock) + Send + Sync + 'static) -> Self {
        Self {
            report: Some(Box::new(report)),
            ..Self::default()
        }
    }

    pub fn run<C, T>(
        &self,
        connection: &Mutex<C>,
        caller: Caller,
        operation: impl FnOnce(&mut C) -> T,
    ) -> Result<T, String> {
        let mut waited = None;
        let mut guard = match connection.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::Poisoned(error)) => return Err(error.to_string()),
            Err(TryLockError::WouldBlock) => {
                let before = self.holding();
                let asked_at = Instant::now();
                let guard = connection.lock().map_err(|error| error.to_string())?;
                waited = Some((before, asked_at));
                guard
            }
        };
        let taken_at = Instant::now();
        let turn = self.taken(caller, taken_at);
        let result = operation(&mut guard);
        self.let_go();
        drop(guard);
        let held = taken_at.elapsed();

        // After the connection is free, so writing the log keeps nobody waiting.
        if let Some((before, asked_at)) = waited {
            let took = taken_at.saturating_duration_since(asked_at);
            if took > self.slow {
                let wait = Wait {
                    holder: before
                        .holder
                        .map(|(holder, since)| (holder, asked_at.saturating_duration_since(since))),
                    served: turn.wrapping_sub(before.turn),
                };
                self.tell(&self.waits, caller, took, Some(wait));
            }
        }
        if held > self.slow {
            self.tell(&self.holds, caller, held, None);
        }
        Ok(result)
    }

    fn holding(&self) -> Holding {
        *self.holding.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The number of uses that had the connection before this one.
    fn taken(&self, caller: Caller, at: Instant) -> u64 {
        let mut holding = self.holding.lock().unwrap_or_else(PoisonError::into_inner);
        holding.holder = Some((caller, at));
        holding.turn
    }

    fn let_go(&self) {
        let mut holding = self.holding.lock().unwrap_or_else(PoisonError::into_inner);
        holding.holder = None;
        holding.turn = holding.turn.wrapping_add(1);
    }

    fn tell(&self, limit: &Mutex<Limit>, caller: Caller, took: Duration, wait: Option<Wait>) {
        let Some(report) = &self.report else {
            return;
        };
        let passed = limit
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pass(Instant::now(), took);
        if let Some(skipped) = passed {
            report(&SlowLibraryLock {
                caller,
                took,
                wait,
                skipped,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{Arc, mpsc},
        thread,
    };

    use tempfile::tempdir;

    use super::*;
    use crate::SqliteLibraryStore;

    type Lines = Arc<Mutex<Vec<String>>>;

    fn watch(slow: Duration) -> (LockWatch, Lines) {
        let lines = Lines::default();
        let seen = lines.clone();
        let mut watch =
            LockWatch::reporting(move |slow| seen.lock().unwrap().push(slow.to_string()));
        watch.slow = slow;
        (watch, lines)
    }

    #[test]
    fn a_storm_gives_a_line_now_and_then_and_at_once_a_much_longer_one() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let mut limit = Limit::default();
        assert_eq!(limit.pass(start, ms(1_100)), Some(0));
        for at in 1..=40 {
            assert_eq!(limit.pass(start + ms(at * 100), ms(1_200)), None);
        }
        assert_eq!(limit.pass(start + ms(4_100), ms(47_000)), Some(40));
        assert_eq!(limit.pass(start + ms(4_200), ms(47_000)), None);
        assert_eq!(limit.pass(start + ms(9_099), ms(1_200)), None);
        assert_eq!(limit.pass(start + ms(9_100), ms(1_200)), Some(2));
    }

    #[test]
    fn a_line_says_what_was_slow_and_who() {
        let caller = Location::caller();
        let place = format!("lock_watch.rs:{}", caller.line());
        let mut slow = SlowLibraryLock {
            caller,
            took: Duration::from_millis(1_250),
            wait: None,
            skipped: 3,
        };
        assert_eq!(
            slow.to_string(),
            format!("event=library_lock_hold_slow took_ms=1250 caller={place} skipped=3")
        );
        slow.wait = Some(Wait {
            holder: None,
            served: 2,
        });
        assert_eq!(
            slow.to_string(),
            format!(
                "event=library_lock_wait_slow took_ms=1250 caller={place} holder=unknown \
                 served_before=2 skipped=3"
            )
        );
    }

    #[test]
    fn only_what_is_over_the_threshold_gives_a_line() {
        let connection = Mutex::new(());
        let (quick, lines) = watch(Duration::from_secs(3_600));
        assert_eq!(quick.run(&connection, Location::caller(), |()| 7), Ok(7));
        assert!(lines.lock().unwrap().is_empty());

        let (slow, lines) = watch(Duration::ZERO);
        let pause = |(): &mut ()| thread::sleep(Duration::from_millis(1));
        slow.run(&connection, Location::caller(), pause).unwrap();
        slow.run(&connection, Location::caller(), pause).unwrap();
        let lines = lines.lock().unwrap();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].starts_with("event=library_lock_hold_slow "));
    }

    #[test]
    fn a_long_hold_and_the_wait_behind_it_name_who_held_the_library() {
        let directory = tempdir().expect("temporary directory");
        let mut store = SqliteLibraryStore::open(&directory.path().join("library.sqlite"))
            .expect("library store");
        let (watch, lines) = watch(Duration::from_millis(50));
        store.watch = watch;
        let (held, is_held) = mpsc::channel();
        let (asking, is_asking) = mpsc::channel();
        let hold_line = line!() + 4;
        thread::scope(|scope| {
            let store = &store;
            scope.spawn(move || {
                store.with_connection(|_| {
                    held.send(()).expect("held");
                    is_asking.recv().expect("asking");
                    thread::sleep(Duration::from_millis(250));
                    Ok(())
                })
            });
            is_held.recv().expect("held");
            asking.send(()).expect("asking");
            store.health_check().expect("the wait");
        });

        let lines = lines.lock().unwrap();
        let holder = format!("lock_watch.rs:{hold_line}");
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines.iter().any(|line| {
            line.starts_with("event=library_lock_hold_slow ")
                && line.contains(&format!(" caller={holder} "))
        }));
        assert!(lines.iter().any(|line| {
            line.starts_with("event=library_lock_wait_slow ")
                && line.contains(" caller=library.rs:")
                && line.contains(&format!(" holder={holder} holder_held_ms="))
                && line.ends_with(" served_before=1 skipped=0")
        }));
    }
}
