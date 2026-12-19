//! The installations whose files something is changing. A fix job or an
//! update holds an installation alone: each takes the launcher's translation
//! and cheats out of the game and puts them back, so neither may meet
//! another change half done (ADR 0094). The commands that write a game's
//! files share the installation among themselves as before, and wait for
//! neither job.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use dla_domain::installation::InstallationId;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileJob {
    Fix,
    Update,
}

impl FileJob {
    /// The code a command refused while this job holds the installation
    /// answers with, for the screen to show its own words.
    fn refusal(self) -> &'static str {
        match self {
            Self::Fix => HELD_BY_FIX,
            Self::Update => HELD_BY_UPDATE,
        }
    }
}

pub const HELD_BY_FIX: &str = "held_by_fix";
pub const HELD_BY_UPDATE: &str = "held_by_update";

enum Held {
    Commands(usize),
    Job(FileJob),
}

#[derive(Default)]
pub struct FileJobs {
    held: Mutex<HashMap<InstallationId, Held>>,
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
        Some(self.handle(installation_id, true))
    }

    /// Holds the installation for a command that writes its files or
    /// starts it, beside any other command. Refused while a fix job or an
    /// update holds it.
    pub fn hold_command(self: &Arc<Self>, installation_id: &str) -> Result<FileHold, String> {
        let installation_id = InstallationId(installation_id.to_owned());
        let mut held = self.lock();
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

    /// Refuses a command that only reads the installation's files while a
    /// fix job holds it.
    pub fn refuse_during_fix(&self, installation_id: &str) -> Result<(), String> {
        match self.lock().get(&InstallationId(installation_id.to_owned())) {
            Some(Held::Job(FileJob::Fix)) => Err(HELD_BY_FIX.to_owned()),
            _ => Ok(()),
        }
    }

    /// Whether a job or a command holds any installation's files.
    pub fn any_held(&self) -> bool {
        !self.lock().is_empty()
    }

    /// Whether a fix job runs for any installation.
    pub fn any_fix(&self) -> bool {
        self.lock()
            .values()
            .any(|held| matches!(held, Held::Job(FileJob::Fix)))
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
    use std::panic::{AssertUnwindSafe, catch_unwind};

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
        assert!(jobs.any_fix());
        drop(fix);
        assert!(!jobs.any_fix());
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
        assert!(!jobs.any_fix());
        drop(update);
        assert!(jobs.hold_command("installation-1").is_ok());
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
}
