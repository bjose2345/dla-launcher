//! Measures what each work takes on the disk, in the background (ADR 0124):
//! one work at a time, at the lowest priority the system gives a thread, and
//! never while a game runs or a job writes the player's files.

use std::{
    cell::Cell,
    sync::{Arc, Condvar, Mutex, PoisonError},
    thread,
    time::{Duration, Instant},
};

use dla_application::{
    launcher_update::LauncherInstallBlockers,
    work_sizes::{WorkFolder, WorkSizeError, WorkSizeService},
};
use dla_domain::{installation::InstallationId, library::WorkSize};
pub const WORK_SIZE_MEASURED_EVENT: &str = "work-size-measured";

const AFTER_START: Duration = Duration::from_secs(20);
const WHILE_BUSY: Duration = if cfg!(test) {
    Duration::from_millis(10)
} else {
    Duration::from_secs(5)
};
/// A folder is read for this long, then rested from for as long as that took.
const READ_FOR: Duration = Duration::from_millis(20);
const LOOK_FOR_JOBS: Duration = Duration::from_millis(250);

pub struct WorkSizeController {
    service: WorkSizeService,
    busy: Arc<dyn LauncherInstallBlockers>,
    woken: Mutex<bool>,
    wake: Condvar,
    measured: Box<dyn Fn(&WorkSize) + Send + Sync>,
}

impl WorkSizeController {
    pub fn new(
        service: WorkSizeService,
        busy: Arc<dyn LauncherInstallBlockers>,
        measured: impl Fn(&WorkSize) + Send + Sync + 'static,
    ) -> Self {
        Self {
            service,
            busy,
            woken: Mutex::new(true),
            wake: Condvar::new(),
            measured: Box::new(measured),
        }
    }

    pub fn start(self: &Arc<Self>) {
        let controller = Arc::clone(self);
        let started = thread::Builder::new()
            .name("dla-work-sizes".to_owned())
            .spawn(move || {
                yield_to_everything();
                thread::sleep(AFTER_START);
                loop {
                    controller.sleep();
                    controller.measure_waiting();
                }
            });
        if let Err(error) = started {
            log::warn!(target: "dla::sizes", "event=work_sizes_not_started error={error}");
        }
    }

    /// Something is about to change files in the work's folder.
    pub fn changing(&self, installation_id: &InstallationId) {
        if let Err(error) = self.service.changing(installation_id) {
            log::warn!(target: "dla::sizes", "event=work_size_not_marked installation_id={} error={error}", installation_id.0);
        }
        self.wake();
    }

    /// What the measured works take on the disk. Asking also has the rest
    /// measured, such as a work whose disk is back.
    pub fn read(&self) -> Result<Vec<WorkSize>, WorkSizeError> {
        let read = self.service.read();
        self.wake();
        read
    }

    fn wake(&self) {
        *self.woken.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.wake.notify_all();
    }

    fn sleep(&self) {
        let mut woken = self
            .wake
            .wait_while(
                self.woken.lock().unwrap_or_else(PoisonError::into_inner),
                |woken| !*woken,
            )
            .unwrap_or_else(PoisonError::into_inner);
        *woken = false;
    }

    fn measure_waiting(&self) {
        let waiting = match self.service.waiting() {
            Ok(waiting) => waiting,
            Err(error) => {
                log::warn!(target: "dla::sizes", "event=work_sizes_not_read error={error}");
                return;
            }
        };
        for work in waiting {
            self.measure(&work);
        }
    }

    /// Measures the work once nothing else writes files, however often it is
    /// interrupted.
    fn measure(&self, work: &WorkFolder) {
        loop {
            while self.busy.blocker().is_some() {
                thread::sleep(WHILE_BUSY);
            }
            let pace = Pace::new(|| self.busy.blocker().is_some());
            let id = &work.installation_id.0;
            match self
                .service
                .measure(work, &dla_sqlite::current_timestamp, &|| pace.keep_on())
            {
                Ok(Some(size)) => {
                    log::debug!(target: "dla::sizes", "event=work_measured installation_id={id} files={} took_ms={}", size.files, pace.started.elapsed().as_millis());
                    (self.measured)(&size);
                    return;
                }
                Ok(None) if pace.interrupted.get() => {}
                // Changed or gone meanwhile: whoever changed it woke the next round.
                Ok(None) => return,
                Err(error) => {
                    log::warn!(target: "dla::sizes", "event=work_not_measured installation_id={id} error={error}");
                    return;
                }
            }
        }
    }
}

/// Rests half of the time and looks out for a job that needs the disk.
struct Pace<Busy> {
    busy: Busy,
    started: Instant,
    reading_since: Cell<Instant>,
    looked_at: Cell<Instant>,
    interrupted: Cell<bool>,
}

impl<Busy: Fn() -> bool> Pace<Busy> {
    fn new(busy: Busy) -> Self {
        let now = Instant::now();
        Self {
            busy,
            started: now,
            reading_since: Cell::new(now),
            looked_at: Cell::new(now),
            interrupted: Cell::new(false),
        }
    }

    fn keep_on(&self) -> bool {
        let read_for = self.reading_since.get().elapsed();
        if read_for >= READ_FOR {
            thread::sleep(read_for);
            self.reading_since.set(Instant::now());
        }
        if self.looked_at.get().elapsed() >= LOOK_FOR_JOBS {
            self.looked_at.set(Instant::now());
            self.interrupted.set((self.busy)());
        }
        !self.interrupted.get()
    }
}

/// The least of the processor, and the disk only when nothing else asks for
/// it. A disk whose scheduler knows no priorities is kept free by the rests.
#[cfg(target_os = "linux")]
fn yield_to_everything() {
    const IOPRIO_WHO_PROCESS: libc::c_int = 1;
    const IOPRIO_CLASS_IDLE: libc::c_int = 3 << 13;
    // SAFETY: both calls take numbers only, and 0 names the calling thread.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 19);
        libc::syscall(
            libc::SYS_ioprio_set,
            IOPRIO_WHO_PROCESS,
            0,
            IOPRIO_CLASS_IDLE,
        );
    }
}

#[cfg(not(target_os = "linux"))]
fn yield_to_everything() {}

#[cfg(test)]
mod tests {
    use super::*;

    use std::{
        fs,
        path::Path,
        sync::atomic::{AtomicBool, Ordering},
    };

    use dla_application::{installation::InstallationStore, work_sizes::WorkSizeStore};
    use dla_domain::installation::{
        ContentItem, InferenceConfidence, Installation, InstallationDetection,
        InstallationOverrides, InstallationPlatform, InstallationStatus, MediaType, RelativePath,
    };
    use dla_domain::launcher_update::LauncherInstallBlocker;
    use dla_scanner::DesktopWorkFolders;
    use dla_sqlite::SqliteLibraryStore;

    struct Installing(AtomicBool);

    impl LauncherInstallBlockers for Installing {
        fn blocker(&self) -> Option<LauncherInstallBlocker> {
            self.0
                .load(Ordering::SeqCst)
                .then_some(LauncherInstallBlocker::Files)
        }
    }

    /// A work added from the folder `work`, which holds `files`.
    fn add(store: &SqliteLibraryStore, root: &Path, work: &str, files: &[String]) {
        store
            .create(&Installation {
                id: InstallationId(work.to_owned()),
                scan_root_id: None,
                root_path: root.to_str().expect("root").to_owned(),
                platform: InstallationPlatform::Linux,
                status: InstallationStatus::NeedsReview,
                detection: InstallationDetection {
                    source_scan_session_id: None,
                    catalog_identity: None,
                    suggested_status: InstallationStatus::NeedsReview,
                    content_items: files
                        .iter()
                        .map(|file| ContentItem {
                            relative_path: RelativePath::parse(format!("{work}/{file}"))
                                .expect("path"),
                            path_key: format!("{work}/{file}"),
                            media_type: MediaType::Audio,
                            size_bytes: None,
                            modified_at: None,
                            confidence: InferenceConfidence::High,
                            reason_codes: vec!["fixture".to_owned()],
                        })
                        .collect(),
                    launch_candidates: Vec::new(),
                    package_inspection: None,
                },
                overrides: InstallationOverrides::default(),
                discovered_at: "2026-12-24T00:00:00Z".to_owned(),
                updated_at: "2026-12-24T00:00:00Z".to_owned(),
            })
            .expect("work");
    }

    fn controller(
        store: &Arc<SqliteLibraryStore>,
        busy: &Arc<Installing>,
    ) -> Arc<WorkSizeController> {
        Arc::new(WorkSizeController::new(
            WorkSizeService::new(
                store.clone(),
                store.clone(),
                store.clone(),
                Arc::new(DesktopWorkFolders),
            ),
            busy.clone(),
            |_| {},
        ))
    }

    #[test]
    fn nothing_is_measured_while_an_install_runs() {
        let folder = tempfile::tempdir().expect("folder");
        fs::create_dir(folder.path().join("work")).expect("work");
        fs::write(folder.path().join("work/track.ogg"), b"sound").expect("file");
        let store = Arc::new(
            SqliteLibraryStore::open(&folder.path().join("library.sqlite")).expect("library"),
        );
        add(&store, folder.path(), "work", &["track.ogg".to_owned()]);
        let busy = Arc::new(Installing(AtomicBool::new(true)));
        let sizes = controller(&store, &busy);

        let measuring = thread::spawn({
            let sizes = Arc::clone(&sizes);
            move || sizes.measure_waiting()
        });
        thread::sleep(Duration::from_millis(300));
        assert_eq!(store.list_sizes().unwrap(), []);
        busy.0.store(false, Ordering::SeqCst);
        measuring.join().expect("measured");
        assert_eq!(sizes.read().unwrap()[0].bytes, 5);
    }

    /// What the first round over a whole Library costs, on a made-up one:
    /// `cargo test -p dla-launcher-tauri -- --ignored --nocapture measuring_a_library`.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "writes a made-up library of 190,000 files"]
    fn measuring_a_library_costs_this_much() {
        let folder = tempfile::tempdir_in(
            std::env::var_os("DLA_WORK_SIZE_COST_FOLDER").unwrap_or_else(|| ".".into()),
        )
        .expect("folder");
        let store = Arc::new(
            SqliteLibraryStore::open(&folder.path().join("library.sqlite")).expect("library"),
        );
        for work in 0..60 {
            let files = match work {
                0..4 => 40_000,
                4..16 => 2_000,
                _ => 130,
            };
            let name = format!("work-{work:02}");
            for file in 0..files {
                let folder = folder
                    .path()
                    .join(&name)
                    .join(format!("data/{}", file / 200));
                if file % 200 == 0 {
                    fs::create_dir_all(&folder).expect("folder");
                }
                fs::write(folder.join(format!("{file}.bin")), [7_u8; 40]).expect("file");
            }
            add(&store, folder.path(), &name, &["data/0/0.bin".to_owned()]);
        }
        let sizes = controller(&store, &Arc::new(Installing(AtomicBool::new(false))));
        let measured = |sizes: &WorkSizeController| {
            let usage = || {
                // SAFETY: the call fills the one structure it is given.
                unsafe {
                    let mut usage = std::mem::zeroed::<libc::rusage>();
                    libc::getrusage(libc::RUSAGE_THREAD, &mut usage);
                    let time = |time: libc::timeval| {
                        Duration::from_secs(time.tv_sec as u64)
                            + Duration::from_micros(time.tv_usec as u64)
                    };
                    (
                        time(usage.ru_utime) + time(usage.ru_stime),
                        usage.ru_inblock,
                    )
                }
            };
            let (begun, before) = (Instant::now(), usage());
            sizes.measure_waiting();
            let after = usage();
            println!(
                "took {:?}, processor {:?}, read {} KiB",
                begun.elapsed(),
                after.0 - before.0,
                (after.1 - before.1) / 2
            );
        };
        measured(&sizes);
        assert_eq!(sizes.read().unwrap().len(), 60);
        for work in 0..60 {
            sizes.changing(&InstallationId(format!("work-{work:02}")));
        }
        measured(&sizes);
        measured(&sizes);
    }

    #[test]
    fn a_measurement_stops_soon_after_a_job_begins_and_says_why() {
        let busy = Cell::new(false);
        let pace = Pace::new(|| busy.get());
        assert!(pace.keep_on());
        busy.set(true);
        let begun = Instant::now();
        while pace.keep_on() {
            assert!(begun.elapsed() < LOOK_FOR_JOBS * 8, "it never looked");
            thread::sleep(Duration::from_millis(1));
        }
        assert!(pace.interrupted.get());
    }

    #[test]
    fn a_measurement_rests_as_long_as_it_reads() {
        let pace = Pace::new(|| false);
        let begun = Instant::now();
        let mut read = Duration::ZERO;
        while begun.elapsed() < Duration::from_millis(400) {
            let reading = Instant::now();
            while reading.elapsed() < Duration::from_millis(5) {
                std::hint::spin_loop();
            }
            read += reading.elapsed();
            assert!(pace.keep_on());
        }
        assert!(read < begun.elapsed() * 6 / 10, "read {read:?}");
    }
}
