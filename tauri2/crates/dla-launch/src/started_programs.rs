//! The programs a game started, which Stop ends with it.
//!
//! Ending a game ends its own process. The programs it started mostly leave
//! by themselves then, but one that hangs does not: the page process of a
//! game on NW.js whose page never loaded kept a processor core busy after
//! Stop.

struct Running {
    id: u32,
    parent: u32,
}

/// The processes `root` started and the ones those started. Windows gives a
/// process id to a new process once the old one has ended, so a process
/// counts as started by its parent only when it began no earlier than it.
fn started_by(root: u32, running: &[Running], began: impl Fn(u32) -> Option<u64>) -> Vec<u32> {
    let mut found = Vec::new();
    let mut parents = vec![root];
    while let Some(parent) = parents.pop() {
        let Some(parent_began) = began(parent) else {
            continue;
        };
        for process in running {
            if process.parent == parent
                && process.id != root
                && !found.contains(&process.id)
                && began(process.id).is_some_and(|child_began| child_began >= parent_began)
            {
                found.push(process.id);
                parents.push(process.id);
            }
        }
    }
    found
}

#[cfg(target_os = "windows")]
pub(crate) use windows::StartedPrograms;

#[cfg(target_os = "windows")]
mod windows {
    use std::mem;

    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME, HANDLE},
        System::Threading::{
            GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
            TerminateProcess,
        },
    };

    use super::{Running, started_by};
    use crate::windows_process::running_processes;

    /// Taken while the game still runs: once it has ended, nothing tells
    /// which programs were its own.
    pub(crate) struct StartedPrograms {
        handles: Vec<HANDLE>,
    }

    impl StartedPrograms {
        pub fn of(game: u32) -> Self {
            let running: Vec<Running> = running_processes()
                .iter()
                .map(|process| Running {
                    id: process.id,
                    parent: process.parent,
                })
                .collect();
            let handles = started_by(game, &running, began)
                .into_iter()
                .filter_map(|process| {
                    // SAFETY: a plain Win32 call; the handle is checked here
                    // and closed in Drop.
                    let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, process) };
                    (!handle.is_null()).then_some(handle)
                })
                .collect();
            Self { handles }
        }

        /// One that has already left is no failure.
        pub fn end(self) {
            for &handle in &self.handles {
                // SAFETY: the handle is valid until Drop and was opened with
                // PROCESS_TERMINATE.
                unsafe {
                    TerminateProcess(handle, 1);
                }
            }
        }
    }

    impl Drop for StartedPrograms {
        fn drop(&mut self) {
            for &handle in &self.handles {
                // SAFETY: each handle was opened by this value and is closed once.
                unsafe {
                    CloseHandle(handle);
                }
            }
        }
    }

    /// When the process began, in Windows' own count of time.
    fn began(process: u32) -> Option<u64> {
        // SAFETY: the handle is checked and closed here; FILETIME is plain
        // data that the call fills.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process);
            if handle.is_null() {
                return None;
            }
            let mut created: FILETIME = mem::zeroed();
            let mut ended: FILETIME = mem::zeroed();
            let mut kernel: FILETIME = mem::zeroed();
            let mut user: FILETIME = mem::zeroed();
            let read = GetProcessTimes(handle, &mut created, &mut ended, &mut kernel, &mut user);
            CloseHandle(handle);
            (read != 0).then(|| {
                (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime)
            })
        }
    }

    #[cfg(test)]
    mod tests {
        use std::{
            process::Command,
            thread::sleep,
            time::{Duration, Instant},
        };

        use super::*;

        const LIMIT: Duration = Duration::from_secs(15);

        fn ping_started_by(parent: u32) -> Option<u32> {
            running_processes()
                .into_iter()
                .find(|process| process.parent == parent && process.runs("PING.EXE"))
                .map(|process| process.id)
        }

        #[test]
        fn a_program_the_game_started_ends_with_it() {
            let mut game = Command::new("cmd")
                .args(["/c", "ping -n 120 127.0.0.1 >nul"])
                .spawn()
                .expect("cmd");
            let started_at = Instant::now();
            let ping = loop {
                if let Some(ping) = ping_started_by(game.id()) {
                    break ping;
                }
                assert!(started_at.elapsed() < LIMIT, "ping did not start");
                sleep(Duration::from_millis(50));
            };

            let started = StartedPrograms::of(game.id());
            game.kill().expect("end cmd");
            game.wait().expect("reap cmd");
            started.end();

            let ended_at = Instant::now();
            while running_processes()
                .iter()
                .any(|process| process.id == ping && process.runs("PING.EXE"))
            {
                assert!(ended_at.elapsed() < LIMIT, "ping still runs");
                sleep(Duration::from_millis(50));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn running(processes: &[(u32, u32)]) -> Vec<Running> {
        processes
            .iter()
            .map(|&(id, parent)| Running { id, parent })
            .collect()
    }

    fn began_in_id_order(process: u32) -> Option<u64> {
        Some(u64::from(process))
    }

    #[test]
    fn the_programs_a_game_started_and_theirs_are_found() {
        let processes = running(&[(10, 1), (20, 10), (21, 10), (30, 20), (40, 2)]);
        let mut found = started_by(10, &processes, began_in_id_order);
        found.sort_unstable();
        assert_eq!(found, [20, 21, 30]);
    }

    #[test]
    fn a_process_older_than_its_parent_was_not_started_by_it() {
        // Process 5 names 10 as its parent, an id a newer process now has.
        let processes = running(&[(10, 1), (5, 10), (20, 10)]);
        assert_eq!(started_by(10, &processes, began_in_id_order), [20]);
    }

    #[test]
    fn a_process_that_cannot_be_asked_is_left_alone() {
        let processes = running(&[(10, 1), (20, 10), (30, 20)]);
        let began = |process: u32| (process != 20).then_some(u64::from(process));
        assert_eq!(started_by(10, &processes, began), Vec::<u32>::new());
    }

    #[test]
    fn ids_that_name_each_other_end_the_search() {
        let processes = running(&[(10, 20), (20, 10)]);
        let began = |_| Some(1);
        assert_eq!(started_by(10, &processes, began), [20]);
    }
}
