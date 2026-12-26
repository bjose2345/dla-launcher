//! The installations whose files something is changing. A fix job, an
//! add-on job (ADR 0120) or an update holds an installation alone: each
//! takes the launcher's translation and cheats out of the game and puts them
//! back, so neither may meet another change half done (ADR 0094). The
//! commands that write a game's files share the installation among
//! themselves as before, and wait for no job; only a start waits, for an
//! add-on that is being renewed.

use std::{
    collections::HashMap,
    sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError},
};

use dla_domain::installation::InstallationId;

use crate::operation::CANCELLATION_CHECK;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileJob {
    Fix,
    Addon,
    /// An add-on's older files changed for its new ones without the player
    /// asking: a start waits for it instead of being refused.
    AddonRenewal,
    Update,
}

impl FileJob {
    /// The code a command refused while this job holds the installation
    /// answers with, for the screen to show its own words.
    fn refusal(self) -> &'static str {
        match self {
            Self::Fix => HELD_BY_FIX,
            Self::Addon | Self::AddonRenewal => HELD_BY_ADDON,
            Self::Update => HELD_BY_UPDATE,
        }
    }
}

pub const HELD_BY_FIX: &str = "held_by_fix";
pub const HELD_BY_ADDON: &str = "held_by_addon";
pub const HELD_BY_UPDATE: &str = "held_by_update";

enum Held {
    Commands(usize),
    Job(FileJob),
}

type OnFree = Box<dyn Fn(&InstallationId) + Send + Sync>;

#[derive(Default)]
pub struct FileJobs {
    held: Mutex<HashMap<InstallationId, Held>>,
    let_go: Condvar,
    on_free: OnceLock<OnFree>,
    on_change: OnceLock<OnFree>,
}

/// The installation held until this is dropped, also when the work it was
/// taken for fails or panics.
pub struct FileHold {
    jobs: Arc<FileJobs>,
    installation_id: InstallationId,
    job: bool,
}

impl Drop for FileHold {
    fn drop(&mut self) {
        let mut held = self.jobs.lock();
        let renewal = matches!(
            held.get(&self.installation_id),
            Some(Held::Job(FileJob::AddonRenewal))
        );
        let empty = match held.get_mut(&self.installation_id) {
            Some(Held::Job(_)) => self.job,
            Some(Held::Commands(count)) if !self.job => {
                *count -= 1;
                *count == 0
            }
            _ => false,
        };
        if empty {
            held.remove(&self.installation_id);
        }
        drop(held);
        self.jobs.let_go.notify_all();
        // A renewal that could not be done would ask for itself for ever.
        if empty
            && !renewal
            && let Some(on_free) = self.jobs.on_free.get()
        {
            on_free(&self.installation_id);
        }
    }
}

impl FileJobs {
    /// Holds the installation alone for the job; `None` while a command or
    /// another job holds it.
    pub fn hold(
        self: &Arc<Self>,
        installation_id: &InstallationId,
        job: FileJob,
    ) -> Option<FileHold> {
        let mut held = self.lock();
        if held.contains_key(installation_id) {
            return None;
        }
        held.insert(installation_id.clone(), Held::Job(job));
        drop(held);
        self.tell_change(installation_id);
        Some(self.handle(installation_id, true))
    }

    /// The same as soon as nothing holds the installation; `None` when
    /// `cancelled` says so first.
    pub fn hold_when_free(
        self: &Arc<Self>,
        installation_id: &InstallationId,
        job: FileJob,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<FileHold> {
        while !cancelled() {
            if let Some(hold) = self.hold(installation_id, job) {
                return Some(hold);
            }
            let held = self.lock();
            if held.contains_key(installation_id) {
                drop(self.let_go.wait_timeout(held, CANCELLATION_CHECK));
            }
        }
        None
    }

    /// Holds the installation for a command that writes its files or
    /// starts it, beside any other command. Refused while a fix job or an
    /// update holds it.
    pub fn hold_command(self: &Arc<Self>, installation_id: &str) -> Result<FileHold, String> {
        let id = InstallationId(installation_id.to_owned());
        let hold = self.hold_command_in(self.lock(), id.clone())?;
        self.tell_change(&id);
        Ok(hold)
    }

    fn hold_command_in(
        self: &Arc<Self>,
        mut held: MutexGuard<'_, HashMap<InstallationId, Held>>,
        installation_id: InstallationId,
    ) -> Result<FileHold, String> {
        match held
            .entry(installation_id.clone())
            .or_insert(Held::Commands(0))
        {
            Held::Job(job) => Err(job.refusal().to_owned()),
            Held::Commands(count) => {
                *count += 1;
                Ok(self.handle(&installation_id, false))
            }
        }
    }

    /// The same for a start of the game: it waits for an add-on that is
    /// being renewed, which the player did not ask for.
    pub fn hold_start(self: &Arc<Self>, installation_id: &str) -> Result<FileHold, String> {
        let id = InstallationId(installation_id.to_owned());
        let held = self
            .let_go
            .wait_while(self.lock(), |held| {
                matches!(held.get(&id), Some(Held::Job(FileJob::AddonRenewal)))
            })
            .unwrap_or_else(PoisonError::into_inner);
        self.hold_command_in(held, id)
    }

    /// Calls `on_free` with each installation that nothing holds any more,
    /// on the thread that let it go. Only the first call counts.
    pub fn when_free(&self, on_free: impl Fn(&InstallationId) + Send + Sync + 'static) {
        let _ = self.on_free.set(Box::new(on_free));
    }

    /// Calls `on_change` with each installation a job or a command takes to
    /// write its files, before it writes any. A start of the game is not
    /// told. Only the first call counts.
    pub fn when_changing(&self, on_change: impl Fn(&InstallationId) + Send + Sync + 'static) {
        let _ = self.on_change.set(Box::new(on_change));
    }

    fn tell_change(&self, installation_id: &InstallationId) {
        if let Some(on_change) = self.on_change.get() {
            on_change(installation_id);
        }
    }

    /// Refuses a command that only reads the installation's files while a
    /// fix or an add-on job holds it.
    pub fn refuse_during_fix(&self, installation_id: &str) -> Result<(), String> {
        match self.lock().get(&InstallationId(installation_id.to_owned())) {
            Some(Held::Job(job @ (FileJob::Fix | FileJob::Addon | FileJob::AddonRenewal))) => {
                Err(job.refusal().to_owned())
            }
            _ => Ok(()),
        }
    }

    /// Whether a job or a command holds any installation's files.
    pub fn any_held(&self) -> bool {
        !self.lock().is_empty()
    }

    /// Refuses a command that writes every installation's files while a fix
    /// or an add-on job runs for any.
    pub fn refuse_during_any_fix(&self) -> Result<(), String> {
        let held = self.lock();
        let job = held.values().find_map(|held| match held {
            Held::Job(job @ (FileJob::Fix | FileJob::Addon | FileJob::AddonRenewal)) => Some(*job),
            _ => None,
        });
        job.map_or(Ok(()), |job| Err(job.refusal().to_owned()))
    }

    fn handle(self: &Arc<Self>, installation_id: &InstallationId, job: bool) -> FileHold {
        FileHold {
            jobs: Arc::clone(self),
            installation_id: installation_id.clone(),
            job,
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<InstallationId, Held>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::{
        panic::{AssertUnwindSafe, catch_unwind},
        sync::atomic::{AtomicBool, Ordering},
        time::{Duration, Instant},
    };

    use super::*;

    fn game() -> InstallationId {
        InstallationId("installation-1".to_owned())
    }

    #[test]
    fn commands_share_an_installation_and_a_fix_waits_for_all_of_them() {
        let jobs = Arc::new(FileJobs::default());
        let first = jobs.hold_command("installation-1").expect("a command");
        let second = jobs
            .hold_command("installation-1")
            .expect("another at once");
        assert_eq!(jobs.refuse_during_fix("installation-1"), Ok(()));
        assert!(jobs.hold(&game(), FileJob::Fix).is_none());
        assert!(jobs.hold(&game(), FileJob::Update).is_none());

        drop(first);
        assert!(jobs.hold(&game(), FileJob::Fix).is_none());
        drop(second);
        let fix = jobs
            .hold(&game(), FileJob::Fix)
            .expect("free once both ended");
        assert_eq!(
            jobs.refuse_during_any_fix().err().as_deref(),
            Some(HELD_BY_FIX)
        );
        drop(fix);
        assert_eq!(jobs.refuse_during_any_fix(), Ok(()));
    }

    #[test]
    fn a_command_is_refused_with_the_jobs_code_while_a_fix_or_an_update_holds_the_game() {
        let jobs = Arc::new(FileJobs::default());
        let fix = jobs.hold(&game(), FileJob::Fix).expect("free");
        assert!(jobs.hold(&game(), FileJob::Update).is_none());
        assert!(jobs.hold(&game(), FileJob::Fix).is_none());
        assert_eq!(
            jobs.hold_command("installation-1").err().as_deref(),
            Some(HELD_BY_FIX)
        );
        assert_eq!(
            jobs.refuse_during_fix("installation-1").err().as_deref(),
            Some(HELD_BY_FIX)
        );
        let other = jobs.hold_command("installation-2").expect("another game");
        assert_eq!(jobs.refuse_during_fix("installation-2"), Ok(()));
        drop((fix, other));

        let update = jobs.hold(&game(), FileJob::Update).expect("free");
        assert_eq!(
            jobs.hold_command("installation-1").err().as_deref(),
            Some(HELD_BY_UPDATE)
        );
        assert_eq!(jobs.refuse_during_fix("installation-1"), Ok(()));
        assert_eq!(jobs.refuse_during_any_fix(), Ok(()));
        drop(update);
        assert!(jobs.hold_command("installation-1").is_ok());
    }

    #[test]
    fn an_add_on_going_into_a_game_is_named_as_what_holds_it() {
        let jobs = Arc::new(FileJobs::default());
        let addon = jobs.hold(&game(), FileJob::Addon).expect("free");
        assert!(jobs.hold(&game(), FileJob::Fix).is_none());
        for refused in [
            jobs.hold_command("installation-1").map(|_| ()),
            jobs.refuse_during_fix("installation-1"),
            jobs.refuse_during_any_fix(),
        ] {
            assert_eq!(refused.err().as_deref(), Some(HELD_BY_ADDON));
        }
        drop(addon);
        assert!(jobs.hold_command("installation-1").is_ok());
    }

    #[test]
    fn a_start_waits_for_a_renewal_and_a_renewal_yields_to_a_start() {
        let jobs = Arc::new(FileJobs::default());
        let renewal = jobs.hold(&game(), FileJob::AddonRenewal).expect("free");
        assert_eq!(
            jobs.hold_command("installation-1").err().as_deref(),
            Some(HELD_BY_ADDON)
        );
        let ended = Arc::new(AtomicBool::new(false));
        let start = std::thread::spawn({
            let (jobs, ended) = (Arc::clone(&jobs), Arc::clone(&ended));
            move || {
                let start = jobs.hold_start("installation-1").expect("after it");
                assert!(ended.load(Ordering::SeqCst), "the start did not wait");
                start
            }
        });
        std::thread::sleep(Duration::from_millis(50));
        ended.store(true, Ordering::SeqCst);
        drop(renewal);
        let start = start.join().expect("the start");
        assert!(jobs.hold(&game(), FileJob::AddonRenewal).is_none());
        drop(start);

        // Any other job refuses a start as before.
        let _fix = jobs.hold(&game(), FileJob::Fix).expect("free");
        assert_eq!(
            jobs.hold_start("installation-1").err().as_deref(),
            Some(HELD_BY_FIX)
        );
    }

    #[test]
    fn whatever_writes_an_installations_files_is_told_before_it_does() {
        let jobs = Arc::new(FileJobs::default());
        let told = Arc::new(Mutex::new(Vec::new()));
        jobs.when_changing({
            let (weak, told) = (Arc::downgrade(&jobs), Arc::clone(&told));
            move |id| {
                assert!(weak.upgrade().expect("in use").any_held());
                told.lock().unwrap().push(id.0.clone());
            }
        });
        let count = || told.lock().unwrap().len();
        drop(jobs.hold(&game(), FileJob::Fix));
        drop(jobs.hold(&game(), FileJob::AddonRenewal));
        assert_eq!(count(), 2);
        let command = jobs.hold_command("installation-1").expect("free");
        assert_eq!(count(), 3);
        assert!(jobs.hold(&game(), FileJob::Update).is_none());
        drop(command);
        drop(jobs.hold_start("installation-1").expect("free"));
        assert_eq!(count(), 3);
        assert_eq!(told.lock().unwrap()[0], "installation-1");
    }

    #[test]
    fn whoever_lets_an_installation_go_tells_it_except_a_renewal() {
        let jobs = Arc::new(FileJobs::default());
        let told = Arc::new(Mutex::new(Vec::new()));
        jobs.when_free({
            // It may take the installation at once.
            let (weak, told) = (Arc::downgrade(&jobs), Arc::clone(&told));
            move |id| {
                let jobs = weak.upgrade().expect("in use");
                assert!(jobs.hold(id, FileJob::AddonRenewal).is_some());
                told.lock().unwrap().push(id.0.clone());
            }
        });
        let count = || told.lock().unwrap().len();
        let first = jobs.hold_command("installation-1").expect("free");
        let second = jobs.hold_command("installation-1").expect("beside it");
        drop(first);
        assert_eq!(count(), 0);
        drop(second);
        assert_eq!(count(), 1);
        drop(jobs.hold(&game(), FileJob::Fix));
        assert_eq!(count(), 2);
        drop(jobs.hold(&game(), FileJob::AddonRenewal));
        assert_eq!(count(), 2);
    }

    #[test]
    fn a_command_that_fails_or_panics_lets_the_game_go() {
        let jobs = Arc::new(FileJobs::default());
        let failed = || -> Result<(), String> {
            let _hold = jobs.hold_command("installation-1")?;
            Err("the game's folder is gone".to_owned())
        };
        assert!(failed().is_err());
        let panicked = catch_unwind(AssertUnwindSafe(|| {
            let _hold = jobs.hold_command("installation-1").expect("free");
            panic!("a command that panics");
        }));
        assert!(panicked.is_err());
        assert!(jobs.hold(&game(), FileJob::Fix).is_some());
    }

    #[test]
    fn an_update_takes_a_game_as_soon_as_it_is_let_go_unless_it_was_stopped() {
        let jobs = Arc::new(FileJobs::default());
        let stopped = AtomicBool::new(false);
        let update = |jobs: &Arc<FileJobs>| {
            let hold =
                jobs.hold_when_free(&game(), FileJob::Update, &|| stopped.load(Ordering::SeqCst));
            (hold, Instant::now())
        };
        let command = jobs.hold_command("installation-1").expect("free");
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| update(&jobs));
            std::thread::sleep(Duration::from_millis(50));
            assert_eq!(jobs.refuse_during_fix("installation-1"), Ok(()));
            let let_go_at = Instant::now();
            drop(command);
            let (hold, held_at) = waiting.join().expect("the wait");
            assert!(hold.is_some());
            // Well below `CANCELLATION_CHECK`, which a wait not woken needs.
            assert!(held_at.duration_since(let_go_at) < Duration::from_millis(250));
        });

        let _fix = jobs.hold(&game(), FileJob::Fix).expect("free again");
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| update(&jobs));
            std::thread::sleep(Duration::from_millis(20));
            stopped.store(true, Ordering::SeqCst);
            assert!(waiting.join().expect("the wait").0.is_none());
        });
        assert!(jobs.hold_command("installation-1").is_err());
    }
}
