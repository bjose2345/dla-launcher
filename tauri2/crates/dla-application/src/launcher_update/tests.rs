use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use dla_domain::{
    delivery::{DeliveryArchive, DeliveryPhase, DeliveryProblem},
    launcher_update::{LauncherInstallBlocker, LauncherPackage, LauncherRelease},
};

use super::*;
use crate::delivery::{DeliveryControl, DeliveryError, DeliveryTransfer};

const CURRENT: &str = "0.1.0-alpha.9";
const NOW: u64 = 1_800_000_000;
const SHA: &str = "ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12";

fn list(version: &str, platforms: &str) -> Vec<u8> {
    format!(
        r#"{{"version":"{version}","notes":"Fixes.","pub_date":"2026-12-14T10:00:00Z",
            "minimum_version":"9.9.9","channel":"later field",{platforms}}}"#
    )
    .into_bytes()
}

fn deb(version: &str) -> String {
    format!(
        r#""platforms":{{
            "windows-x86_64":{{"file":"{version}/setup.exe","size":"not a number"}},
            "linux-x86_64":{{"file":"{version}/dla-launcher_{version}_amd64.deb","size":190000000,
                "sha256":"{}","signature":"c2lnbmF0dXJl","arch":"amd64"}}
        }}"#,
        SHA.to_ascii_uppercase()
    )
}

#[test]
fn reads_the_list_past_fields_it_does_not_know() {
    let release = evaluate(
        &list("0.1.0-alpha.10", &deb("0.1.0-alpha.10")),
        CURRENT,
        LauncherPackage::Deb,
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        release,
        LauncherRelease {
            version: "0.1.0-alpha.10".into(),
            remote_path:
                "/releases/dla-launcher/0.1.0-alpha.10/dla-launcher_0.1.0-alpha.10_amd64.deb".into(),
            file_name: "dla-launcher_0.1.0-alpha.10_amd64.deb".into(),
            size: 190_000_000,
            sha256: SHA.into(),
            signature: "c2lnbmF0dXJl".into(),
        }
    );
}

#[test]
fn offers_only_a_later_version_for_this_copy() {
    let same = list(CURRENT, &deb(CURRENT));
    assert_eq!(evaluate(&same, CURRENT, LauncherPackage::Deb), Ok(None));
    let older = list("0.1.0-alpha.8", &deb("0.1.0-alpha.8"));
    assert_eq!(evaluate(&older, CURRENT, LauncherPackage::Deb), Ok(None));
    let windows_only = list("0.1.0-alpha.10", r#""platforms":{}"#);
    assert_eq!(
        evaluate(&windows_only, CURRENT, LauncherPackage::Deb),
        Ok(None)
    );
    let nightly = list("0.1.0-alpha.9.nightly.20261220", &deb("n"));
    assert!(
        evaluate(&nightly, CURRENT, LauncherPackage::Deb)
            .unwrap()
            .is_some()
    );
}

#[test]
fn refuses_a_list_it_cannot_trust() {
    let platform = |file: &str, size: &str, sha: &str, signature: &str| {
        list(
            "0.1.0-alpha.10",
            &format!(
                r#""platforms":{{"linux-x86_64":{{"file":"{file}","size":{size},"sha256":"{sha}","signature":"{signature}"}}}}"#
            ),
        )
    };
    let refused = |bytes: Vec<u8>| evaluate(&bytes, CURRENT, LauncherPackage::Deb).is_err();
    assert!(refused(b"not json".to_vec()));
    let broken_windows_entry = list("0.1.0-alpha.10", &deb("0.1.0-alpha.10"));
    assert!(evaluate(&broken_windows_entry, CURRENT, LauncherPackage::NsisSetup).is_err());
    assert!(refused(list("alpha.10", &deb("x"))));
    assert!(refused(platform("../secret.deb", "10", SHA, "c2ln")));
    assert!(refused(platform("a/./b.deb", "10", SHA, "c2ln")));
    assert!(refused(platform("a/b:c.deb", "10", SHA, "c2ln")));
    assert!(refused(platform("a/launcher.AppImage", "10", SHA, "c2ln")));
    assert!(refused(platform("a/launcher.deb", "0", SHA, "c2ln")));
    assert!(refused(platform(
        "a/launcher.deb",
        "3000000000",
        SHA,
        "c2ln"
    )));
    assert!(refused(platform("a/launcher.deb", "10", "abc", "c2ln")));
    assert!(refused(platform("a/launcher.deb", "10", SHA, " ")));
    assert!(!refused(platform("a/launcher.DEB", "10", SHA, "c2ln")));
}

#[derive(Default)]
struct World {
    ready: bool,
    answer: Option<Result<Option<Vec<u8>>, DeliveryError>>,
    fetched: Option<Result<(), DeliveryError>>,
    fetches: usize,
    verified: Vec<Result<(), VerifyFailure>>,
    verifies: usize,
    opened: Vec<PathBuf>,
    open_result: Option<Result<InstallStart, String>>,
    blocker: Option<LauncherInstallBlocker>,
    record: Option<LauncherUpdateRecord>,
    automatic: Option<bool>,
    kept: Vec<Option<String>>,
    views: Vec<LauncherUpdateView>,
    hand_out_to: Option<PathBuf>,
    taken_back: Vec<PathBuf>,
    verified_paths: Vec<PathBuf>,
    /// What the player's own installer was given (stage 1 beside a
    /// one-click installer).
    opened_for_player: Vec<PathBuf>,
}

#[derive(Clone, Default)]
struct Fake(Arc<Mutex<World>>);

impl Fake {
    fn world(&self) -> std::sync::MutexGuard<'_, World> {
        self.0.lock().unwrap()
    }
}

impl LauncherReleaseFeed for Fake {
    fn ready(&self) -> bool {
        self.world().ready
    }

    fn latest(&self) -> Result<Option<Vec<u8>>, DeliveryError> {
        self.world()
            .answer
            .take()
            .expect("an answer from the folder")
    }
}

impl DeliveryTransfer for Fake {
    fn fetch(
        &self,
        archive: &DeliveryArchive,
        folder: &str,
        control: &dyn DeliveryControl,
        progress: &mut dyn FnMut(DeliveryPhase, u64),
    ) -> Result<(), DeliveryError> {
        assert_eq!(Path::new(folder), Path::new("/data/updates/0.1.0-alpha.10"));
        assert_eq!(archive.remote_path.as_deref(), Some(REMOTE));
        control.check()?;
        progress(DeliveryPhase::Receiving, archive.size / 2);
        progress(DeliveryPhase::Receiving, archive.size);
        let mut world = self.world();
        world.fetches += 1;
        world.fetched.take().unwrap_or(Ok(()))
    }

    fn clear(&self, _: &str, _: &[DeliveryArchive], _: &[String]) -> Result<bool, DeliveryError> {
        unreachable!("the updater keeps its own folder")
    }
}

impl LauncherInstallerVerifier for Fake {
    fn verify(&self, installer: &Path, _: &LauncherRelease) -> Result<(), VerifyFailure> {
        assert!(installer == Path::new(INSTALLER) || installer == Path::new(COPY));
        let mut world = self.world();
        world.verifies += 1;
        world.verified_paths.push(installer.to_path_buf());
        if world.verified.is_empty() {
            Ok(())
        } else {
            world.verified.remove(0)
        }
    }
}

impl LauncherInstaller for Fake {
    fn open(&self, installer: &Path, release: &LauncherRelease) -> Result<InstallStart, String> {
        assert_eq!((release.sha256.as_str(), release.size), (SHA, 190_000_000));
        let mut world = self.world();
        world.opened.push(installer.to_path_buf());
        world
            .open_result
            .take()
            .unwrap_or(Ok(InstallStart::Replacing))
    }
}

/// The system's own installer beside a one-click installer.
struct ForPlayer(Fake);

impl LauncherInstaller for ForPlayer {
    fn open(&self, installer: &Path, release: &LauncherRelease) -> Result<InstallStart, String> {
        assert_eq!(release.sha256, SHA);
        self.0
            .world()
            .opened_for_player
            .push(installer.to_path_buf());
        Ok(InstallStart::Opened)
    }
}

impl LauncherInstallBlockers for Fake {
    fn blocker(&self) -> Option<LauncherInstallBlocker> {
        self.world().blocker
    }
}

impl LauncherUpdateStore for Fake {
    fn read_record(&self) -> Result<Option<LauncherUpdateRecord>, String> {
        Ok(self.world().record.clone())
    }

    fn write_record(&self, record: &LauncherUpdateRecord) -> Result<(), String> {
        self.world().record = Some(record.clone());
        Ok(())
    }

    fn read_automatic(&self) -> Result<Option<bool>, String> {
        Ok(self.world().automatic)
    }

    fn write_automatic(&self, automatic: bool) -> Result<(), String> {
        self.world().automatic = Some(automatic);
        Ok(())
    }

    fn folder(&self, version: &str) -> PathBuf {
        PathBuf::from("/data/updates").join(version)
    }

    fn remove_downloads(&self, keep: Option<&str>) -> Result<(), String> {
        self.world().kept.push(keep.map(str::to_owned));
        Ok(())
    }

    fn hand_out(
        &self,
        installer: &Path,
        release: &LauncherRelease,
    ) -> Result<Option<PathBuf>, String> {
        assert_eq!(installer, Path::new(INSTALLER));
        assert_eq!(release.sha256, SHA);
        Ok(self.world().hand_out_to.clone())
    }

    fn take_back(&self, copy: &HandedOut) {
        assert_eq!((copy.size, copy.sha256.as_str()), (190_000_000, SHA));
        self.world().taken_back.push(copy.path.clone());
    }
}

impl LauncherUpdateEvents for Fake {
    fn changed(&self, view: &LauncherUpdateView) {
        self.world().views.push(view.clone());
    }
}

const REMOTE: &str = "/releases/dla-launcher/0.1.0-alpha.10/dla-launcher_0.1.0-alpha.10_amd64.deb";
const INSTALLER: &str = "/data/updates/0.1.0-alpha.10/dla-launcher_0.1.0-alpha.10_amd64.deb";
const COPY: &str = "/home/member/Downloads/dla-launcher_0.1.0-alpha.10_amd64.deb";

struct Go;

impl DeliveryControl for Go {
    fn check(&self) -> Result<(), DeliveryError> {
        Ok(())
    }
}

struct Stop;

impl DeliveryControl for Stop {
    fn check(&self) -> Result<(), DeliveryError> {
        Err(DeliveryError::Paused)
    }
}

fn service(fake: &Fake, package: Option<LauncherPackage>) -> LauncherUpdateService {
    service_with(fake, package, None)
}

/// A service whose `installer` installs in one click, with the player's own
/// installer beside it.
fn one_click(fake: &Fake) -> LauncherUpdateService {
    let player: Arc<dyn LauncherInstaller> = Arc::new(ForPlayer(fake.clone()));
    service_with(fake, Some(LauncherPackage::Deb), Some(player))
}

fn service_with(
    fake: &Fake,
    package: Option<LauncherPackage>,
    player_installer: Option<Arc<dyn LauncherInstaller>>,
) -> LauncherUpdateService {
    LauncherUpdateService::new(
        CURRENT.into(),
        package,
        LauncherUpdatePorts {
            feed: Arc::new(fake.clone()),
            transfer: Arc::new(fake.clone()),
            verifier: Arc::new(fake.clone()),
            installer: Arc::new(fake.clone()),
            player_installer,
            blockers: Arc::new(fake.clone()),
            store: Arc::new(fake.clone()),
            events: Arc::new(fake.clone()),
        },
    )
}

fn signed_in() -> Fake {
    let fake = Fake::default();
    fake.world().ready = true;
    fake
}

fn answer(fake: &Fake, answer: Result<Option<Vec<u8>>, DeliveryError>) {
    fake.world().answer = Some(answer);
}

fn later_release() -> Vec<u8> {
    list("0.1.0-alpha.10", &deb("0.1.0-alpha.10"))
}

/// Signed in, checked and downloaded: the update is ready.
fn ready(fake: &Fake) -> LauncherUpdateService {
    let updates = service(fake, Some(LauncherPackage::Deb));
    updates.signed_in(NOW);
    answer(fake, Ok(Some(later_release())));
    updates.check(NOW);
    updates.download(NOW, &Go);
    assert!(updates.view().ready);
    updates
}

#[test]
fn checks_after_sign_in_downloads_by_itself_and_asks_before_installing() {
    let fake = signed_in();
    let updates = service(&fake, Some(LauncherPackage::Deb));
    assert!(updates.automatic());
    assert_eq!(updates.next_step(NOW), Some(LauncherUpdateStep::Check));
    updates.signed_in(NOW);
    answer(&fake, Ok(Some(later_release())));
    updates.check(NOW);
    let view = updates.view();
    assert_eq!(view.answer, Some(LauncherUpdateAnswer::Newer));
    assert_eq!(view.latest.as_deref(), Some("0.1.0-alpha.10"));
    assert!(!view.ready);
    assert_eq!(updates.next_step(NOW), Some(LauncherUpdateStep::Download));
    updates.download(NOW, &Go);
    let view = updates.view();
    assert!(view.ready && view.notice);
    assert_eq!(view.download, None);
    assert_eq!(
        fake.world().kept.last(),
        Some(&Some("0.1.0-alpha.10".to_owned()))
    );
    let shown: Vec<_> = fake
        .world()
        .views
        .iter()
        .filter_map(|view| view.download)
        .collect();
    assert_eq!(
        shown.last(),
        Some(&LauncherUpdateProgress {
            received: 190_000_000,
            total: 190_000_000
        })
    );
    assert!(
        fake.world().opened.is_empty(),
        "nothing installs without a click"
    );
    assert_eq!(updates.next_step(NOW), None);
}

#[test]
fn waits_six_hours_between_checks_and_skips_one_right_after_another() {
    let fake = signed_in();
    let updates = service(&fake, Some(LauncherPackage::Deb));
    answer(&fake, Ok(Some(list(CURRENT, &deb(CURRENT)))));
    updates.check(NOW);
    assert_eq!(updates.view().answer, Some(LauncherUpdateAnswer::UpToDate));
    updates.signed_in(NOW + 60);
    assert_eq!(updates.next_step(NOW + 60), None);
    assert_eq!(updates.next_step(NOW + EVERY - 1), None);
    assert_eq!(
        updates.next_step(NOW + EVERY),
        Some(LauncherUpdateStep::Check)
    );
    updates.signed_in(NOW + 3600);
    assert_eq!(
        updates.next_step(NOW + 3600),
        Some(LauncherUpdateStep::Check)
    );
}

#[test]
fn a_refusal_or_a_missing_list_is_quietly_nothing() {
    let fake = signed_in();
    let updates = service(&fake, Some(LauncherPackage::Deb));
    answer(&fake, Ok(None));
    updates.check(NOW);
    let view = updates.view();
    assert_eq!(view.answer, Some(LauncherUpdateAnswer::Nothing));
    assert_eq!(view.problem, None);
    assert_eq!(updates.next_step(NOW), None);

    answer(&fake, Ok(Some(later_release())));
    updates.ask_check().unwrap();
    updates.check(NOW);
    fake.world().fetched = Some(Err(DeliveryError::problem(
        DeliveryProblem::Forbidden,
        "no",
    )));
    updates.download(NOW, &Go);
    let view = updates.view();
    assert_eq!(view.answer, Some(LauncherUpdateAnswer::Nothing));
    assert_eq!((view.latest, view.problem), (None, None));
}

#[test]
fn a_ready_update_stays_installable_when_the_folder_no_longer_answers_the_account() {
    let fake = signed_in();
    let updates = ready(&fake);
    answer(&fake, Ok(None));
    updates.check(NOW + EVERY);
    let view = updates.view();
    assert!(view.ready);
    assert_eq!(view.latest.as_deref(), Some("0.1.0-alpha.10"));
    assert_eq!(view.problem, None);
    assert_eq!(updates.next_step(NOW + EVERY), None);
    assert_eq!(updates.install().unwrap(), InstallStart::Replacing);

    let fake = signed_in();
    let updates = service(&fake, Some(LauncherPackage::Deb));
    answer(&fake, Ok(Some(later_release())));
    updates.check(NOW);
    answer(&fake, Ok(None));
    updates.check(NOW + EVERY);
    let view = updates.view();
    assert_eq!(view.answer, Some(LauncherUpdateAnswer::Nothing));
    assert_eq!(view.latest, None, "a release not downloaded yet goes");
}

#[test]
fn a_list_without_that_version_takes_a_ready_update_back() {
    let fake = signed_in();
    let updates = ready(&fake);
    answer(&fake, Ok(Some(list(CURRENT, &deb(CURRENT)))));
    updates.check(NOW + EVERY);
    let view = updates.view();
    assert!(!view.ready);
    assert_eq!(view.answer, Some(LauncherUpdateAnswer::UpToDate));
    assert_eq!(view.latest, None);
    assert!(matches!(
        updates.install(),
        Err(LauncherUpdateError::NotReady)
    ));
}

#[test]
fn a_failed_check_says_so_and_waits_before_asking_again() {
    let fake = signed_in();
    let updates = service(&fake, Some(LauncherPackage::Deb));
    answer(
        &fake,
        Err(DeliveryError::problem(
            DeliveryProblem::Unreachable,
            "offline",
        )),
    );
    updates.check(NOW);
    assert_eq!(updates.view().problem, Some(LauncherUpdateProblem::Check));
    assert_eq!(updates.next_step(NOW + 60), None);
    assert_eq!(
        updates.next_step(NOW + 1800),
        Some(LauncherUpdateStep::Check)
    );

    answer(
        &fake,
        Err(DeliveryError::problem(DeliveryProblem::Busy, "busy")),
    );
    updates.check(NOW + 1800);
    assert_eq!(
        updates.view().problem,
        None,
        "an automatic check stays quiet"
    );
    assert_eq!(updates.next_step(NOW + 1900), None);
    assert_eq!(
        updates.next_step(NOW + 1920),
        Some(LauncherUpdateStep::Check)
    );
}

#[test]
fn with_the_switch_off_nothing_is_automatic_but_check_now_and_download_work() {
    let fake = signed_in();
    fake.world().automatic = Some(false);
    let updates = service(&fake, Some(LauncherPackage::Deb));
    updates.signed_in(NOW);
    assert_eq!(updates.next_step(NOW), None);
    assert_eq!(updates.next_step(NOW + 10 * EVERY), None);
    updates.ask_check().unwrap();
    assert_eq!(updates.next_step(NOW), Some(LauncherUpdateStep::Check));
    answer(&fake, Ok(Some(later_release())));
    updates.check(NOW);
    assert_eq!(updates.view().answer, Some(LauncherUpdateAnswer::Newer));
    assert_eq!(updates.next_step(NOW), None, "no download by itself");
    assert!(!updates.download_wanted());
    updates.ask_download().unwrap();
    assert!(updates.download_wanted());
    assert_eq!(updates.next_step(NOW), Some(LauncherUpdateStep::Download));
    updates.download(NOW, &Go);
    assert!(updates.view().ready);
    assert!(!updates.download_wanted());

    updates.set_automatic(true).unwrap();
    assert_eq!(fake.world().automatic, Some(true));
    assert!(updates.view().automatic);
}

#[test]
fn a_paused_download_stays_pending_without_a_problem() {
    let fake = signed_in();
    let updates = service(&fake, Some(LauncherPackage::Deb));
    answer(&fake, Ok(Some(later_release())));
    updates.check(NOW);
    updates.download(NOW, &Stop);
    let view = updates.view();
    assert!(!view.ready);
    assert_eq!((view.download, view.problem), (None, None));
    assert_eq!(updates.next_step(NOW), Some(LauncherUpdateStep::Download));
}

#[test]
fn a_wrong_size_or_hash_or_signature_keeps_nothing() {
    for (fetched, verified) in [
        (
            Err(DeliveryError::problem(DeliveryProblem::Corrupt, "hash")),
            None,
        ),
        (Ok(()), Some(VerifyFailure::Contents)),
        (Ok(()), Some(VerifyFailure::Signature)),
        (Ok(()), Some(VerifyFailure::Missing)),
    ] {
        let fake = signed_in();
        let updates = service(&fake, Some(LauncherPackage::Deb));
        answer(&fake, Ok(Some(later_release())));
        updates.check(NOW);
        fake.world().fetched = Some(fetched);
        fake.world().verified = verified.into_iter().map(Err).collect();
        updates.download(NOW, &Go);
        let view = updates.view();
        assert!(!view.ready);
        assert_eq!(view.problem, Some(LauncherUpdateProblem::Verify));
        assert_eq!(updates.next_step(NOW + 60), None);
        assert_eq!(
            updates.next_step(NOW + 1800),
            Some(LauncherUpdateStep::Download)
        );
    }
}

#[test]
fn the_notice_shows_once_per_version_and_later_leaves_the_dot() {
    let fake = signed_in();
    let updates = ready(&fake);
    assert!(updates.view().notice);
    updates.later("0.1.0-alpha.8");
    assert!(
        updates.view().notice,
        "only the version the notice is about"
    );
    let view = updates.later("0.1.0-alpha.10");
    assert!(view.ready && !view.notice);
    let restarted = service(&fake, Some(LauncherPackage::Deb));
    assert!(!restarted.view().notice, "answered once, for good");
    assert!(restarted.view().ready);

    let later = list("0.1.0-alpha.11", &deb("0.1.0-alpha.11"));
    answer(&fake, Ok(Some(later)));
    restarted.ask_check().unwrap();
    restarted.check(NOW);
    let mut world = fake.world();
    let record = world.record.as_mut().unwrap();
    assert!(!record.downloaded);
    assert_eq!(record.noticed.as_deref(), Some("0.1.0-alpha.10"));
}

#[test]
fn install_is_refused_while_a_game_runs_or_files_are_busy() {
    let fake = signed_in();
    let updates = ready(&fake);
    for blocker in [LauncherInstallBlocker::Game, LauncherInstallBlocker::Files] {
        fake.world().blocker = Some(blocker);
        assert_eq!(updates.view().blocked, Some(blocker));
        assert!(
            matches!(updates.install(), Err(LauncherUpdateError::Blocked(found)) if found == blocker)
        );
    }
    assert!(fake.world().opened.is_empty());
    fake.world().blocker = None;
    assert_eq!(updates.view().blocked, None);
    assert_eq!(updates.install().unwrap(), InstallStart::Replacing);
    assert_eq!(fake.world().opened, vec![PathBuf::from(INSTALLER)]);
}

#[test]
fn install_verifies_again_and_opens_only_a_verified_installer() {
    let fake = signed_in();
    let updates = ready(&fake);
    let verifies = fake.world().verifies;
    fake.world().verified = vec![Err(VerifyFailure::Signature)];
    assert!(matches!(
        updates.install(),
        Err(LauncherUpdateError::NotVerified)
    ));
    assert_eq!(fake.world().verifies, verifies + 1);
    assert!(fake.world().opened.is_empty());
    let view = updates.view();
    assert!(!view.ready);
    assert_eq!(view.problem, Some(LauncherUpdateProblem::Verify));
    assert_eq!(fake.world().kept.last(), Some(&None));
}

#[test]
fn an_installer_opened_beside_the_launcher_answers_the_notice() {
    let fake = signed_in();
    let updates = ready(&fake);
    fake.world().open_result = Some(Ok(InstallStart::Opened));
    assert_eq!(updates.install().unwrap(), InstallStart::Opened);
    let view = updates.view();
    assert!(view.opened && view.ready && !view.notice);

    fake.world().open_result = Some(Err("no program".into()));
    assert!(matches!(
        updates.install(),
        Err(LauncherUpdateError::Install(_))
    ));
    assert_eq!(updates.view().problem, Some(LauncherUpdateProblem::Install));
}

#[test]
fn a_ready_update_installs_without_sign_in() {
    let fake = signed_in();
    let updates = ready(&fake);
    fake.world().ready = false;
    assert_eq!(updates.next_step(NOW + 10 * EVERY), None);
    assert!(!updates.view().signed_in);
    assert_eq!(updates.install().unwrap(), InstallStart::Replacing);
}

#[test]
fn a_changed_installer_on_disk_is_downloaded_again() {
    let fake = signed_in();
    let updates = ready(&fake);
    fake.world().verified = vec![Err(VerifyFailure::Contents)];
    updates.recheck();
    assert!(!updates.view().ready);
    assert_eq!(updates.next_step(NOW), Some(LauncherUpdateStep::Download));
}

#[test]
fn a_version_installed_since_is_forgotten_at_start() {
    let fake = signed_in();
    ready(&fake);
    let restarted = LauncherUpdateService::new(
        "0.1.0-alpha.10".into(),
        Some(LauncherPackage::Deb),
        LauncherUpdatePorts {
            feed: Arc::new(fake.clone()),
            transfer: Arc::new(fake.clone()),
            verifier: Arc::new(fake.clone()),
            installer: Arc::new(fake.clone()),
            player_installer: None,
            blockers: Arc::new(fake.clone()),
            store: Arc::new(fake.clone()),
            events: Arc::new(fake.clone()),
        },
    );
    let view = restarted.view();
    assert!(!view.ready);
    assert_eq!(view.latest, None);
    assert_eq!(fake.world().kept.last(), Some(&None));
    assert_eq!(
        fake.world().record.as_ref().unwrap().last_checked,
        Some(NOW)
    );
}

#[test]
fn a_copy_that_does_not_update_itself_does_nothing() {
    let fake = signed_in();
    let updates = service(&fake, None);
    assert!(!updates.view().available);
    assert_eq!(updates.next_step(NOW), None);
    assert!(matches!(updates.ask_check(), Err(LauncherUpdateError::Off)));
    assert!(matches!(
        updates.set_automatic(false),
        Err(LauncherUpdateError::Off)
    ));
    assert!(matches!(
        updates.install(),
        Err(LauncherUpdateError::NotReady)
    ));
}

#[test]
fn an_installer_handed_out_is_verified_there_and_taken_back_with_its_download() {
    let fake = signed_in();
    fake.world().hand_out_to = Some(PathBuf::from(COPY));
    let updates = ready(&fake);
    fake.world().verified_paths.clear();
    fake.world().open_result = Some(Ok(InstallStart::Opened));
    assert_eq!(updates.install().unwrap(), InstallStart::Opened);
    assert_eq!(
        fake.world().verified_paths,
        vec![PathBuf::from(INSTALLER), PathBuf::from(COPY)]
    );
    assert_eq!(fake.world().opened, vec![PathBuf::from(COPY)]);
    let record = fake.world().record.clone().unwrap();
    assert_eq!(
        record.handed_out.map(|copy| copy.path),
        Some(PathBuf::from(COPY))
    );
    assert!(fake.world().taken_back.is_empty());

    answer(&fake, Ok(Some(list(CURRENT, &deb(CURRENT)))));
    updates.check(NOW + EVERY);
    assert_eq!(fake.world().taken_back, vec![PathBuf::from(COPY)]);
    assert_eq!(fake.world().record.clone().unwrap().handed_out, None);
}

#[test]
fn a_copy_handed_out_goes_when_its_version_runs() {
    let fake = signed_in();
    fake.world().hand_out_to = Some(PathBuf::from(COPY));
    let updates = ready(&fake);
    updates.install().unwrap();
    LauncherUpdateService::new(
        "0.1.0-alpha.10".into(),
        Some(LauncherPackage::Deb),
        LauncherUpdatePorts {
            feed: Arc::new(fake.clone()),
            transfer: Arc::new(fake.clone()),
            verifier: Arc::new(fake.clone()),
            installer: Arc::new(fake.clone()),
            player_installer: None,
            blockers: Arc::new(fake.clone()),
            store: Arc::new(fake.clone()),
            events: Arc::new(fake.clone()),
        },
    );
    assert_eq!(fake.world().taken_back, vec![PathBuf::from(COPY)]);
    assert_eq!(fake.world().record.clone().unwrap().handed_out, None);
}

#[test]
fn a_copy_that_does_not_verify_is_not_opened() {
    let fake = signed_in();
    fake.world().hand_out_to = Some(PathBuf::from(COPY));
    let updates = ready(&fake);
    fake.world().verified = vec![Ok(()), Err(VerifyFailure::Contents)];
    assert!(matches!(
        updates.install(),
        Err(LauncherUpdateError::Install(_))
    ));
    assert!(fake.world().opened.is_empty());
    let view = updates.view();
    assert!(view.ready, "the download itself is still the verified one");
    assert_eq!(view.problem, Some(LauncherUpdateProblem::Install));
    assert_eq!(fake.world().record.clone().unwrap().handed_out, None);
}

#[test]
fn an_install_that_did_not_finish_leaves_the_update_ready_with_a_short_notice() {
    for (why, problem) in [
        (InstallReturn::Cancelled, None),
        (InstallReturn::Failed, Some(LauncherUpdateProblem::Install)),
    ] {
        let fake = signed_in();
        ready(&fake);
        let restarted = service(&fake, Some(LauncherPackage::Deb));
        restarted.install().unwrap();
        let back = service(&fake, Some(LauncherPackage::Deb));
        let view = back.came_back(why);
        assert!(
            view.ready && !view.notice,
            "Install answered the corner notice"
        );
        assert_eq!(view.not_installed, Some(why));
        assert_eq!(view.problem, problem);
        assert_eq!(back.next_step(NOW), None, "nothing to download again");

        let view = back.later("0.1.0-alpha.10");
        assert_eq!(view.not_installed, None, "shown once");
        assert!(view.ready);

        back.came_back(why);
        fake.world().open_result = Some(Ok(InstallStart::Replacing));
        assert_eq!(back.install().unwrap(), InstallStart::Replacing);
        let view = back.view();
        assert_eq!((view.not_installed, view.problem), (None, None));
    }
}

#[test]
fn a_return_without_a_ready_update_shows_nothing() {
    let fake = signed_in();
    let updates = service(&fake, Some(LauncherPackage::Deb));
    let view = updates.came_back(InstallReturn::Failed);
    assert_eq!((view.not_installed, view.problem), (None, None));

    let ready_now = ready(&fake);
    ready_now.came_back(InstallReturn::Cancelled);
    answer(
        &fake,
        Ok(Some(list("0.1.0-alpha.11", &deb("0.1.0-alpha.11")))),
    );
    ready_now.ask_check().unwrap();
    ready_now.check(NOW);
    assert_eq!(
        ready_now.view().not_installed,
        None,
        "only about the version the install was for"
    );
}

#[test]
fn a_failed_one_click_install_opens_that_version_for_the_player_next() {
    let fake = signed_in();
    fake.world().hand_out_to = Some(PathBuf::from(COPY));
    ready(&fake);
    let first = one_click(&fake);
    assert_eq!(first.install().unwrap(), InstallStart::Replacing);
    assert_eq!(fake.world().opened, vec![PathBuf::from(INSTALLER)]);
    assert!(
        fake.world().opened_for_player.is_empty(),
        "one click installs the download itself, no copy"
    );
    assert_eq!(fake.world().record.clone().unwrap().handed_out, None);

    one_click(&fake).came_back(InstallReturn::Failed);
    let restarted = one_click(&fake);
    fake.world().verified_paths.clear();
    assert_eq!(restarted.install().unwrap(), InstallStart::Opened);
    assert_eq!(fake.world().opened.len(), 1, "no second one-click try");
    assert_eq!(fake.world().opened_for_player, vec![PathBuf::from(COPY)]);
    assert_eq!(
        fake.world().verified_paths,
        vec![PathBuf::from(INSTALLER), PathBuf::from(COPY)]
    );
    let view = restarted.view();
    assert!(view.opened, "the stage 1 block: installer opened");
    assert_eq!(view.problem, None);
    assert_eq!(
        fake.world()
            .record
            .clone()
            .unwrap()
            .handed_out
            .map(|copy| copy.path),
        Some(PathBuf::from(COPY))
    );
}

#[test]
fn a_cancelled_password_box_keeps_the_one_click_install() {
    let fake = signed_in();
    fake.world().hand_out_to = Some(PathBuf::from(COPY));
    ready(&fake);
    one_click(&fake).install().unwrap();
    let back = one_click(&fake);
    back.came_back(InstallReturn::Cancelled);
    assert_eq!(back.install().unwrap(), InstallStart::Replacing);
    assert_eq!(fake.world().opened.len(), 2);
    assert!(fake.world().opened_for_player.is_empty());
}

#[test]
fn only_the_version_that_failed_opens_for_the_player() {
    let fake = signed_in();
    ready(&fake);
    one_click(&fake).install().unwrap();
    one_click(&fake).came_back(InstallReturn::Failed);
    let mut record = fake.world().record.clone().unwrap();
    record.one_click_failed = Some("0.1.0-alpha.9.1".into());
    fake.world().record = Some(record);
    one_click(&fake).install().unwrap();
    assert_eq!(fake.world().opened.len(), 2);
    assert!(fake.world().opened_for_player.is_empty());
}

#[test]
fn without_a_player_installer_a_failure_leaves_the_one_installer() {
    let fake = signed_in();
    fake.world().hand_out_to = Some(PathBuf::from(COPY));
    let updates = ready(&fake);
    updates.came_back(InstallReturn::Failed);
    fake.world().open_result = Some(Ok(InstallStart::Opened));
    assert_eq!(updates.install().unwrap(), InstallStart::Opened);
    assert_eq!(fake.world().opened, vec![PathBuf::from(COPY)]);
}

#[test]
fn a_record_of_the_first_stage_reads_without_the_new_field() {
    let record: LauncherUpdateRecord = serde_json::from_str(
        r#"{"lastChecked":1,"answer":"newer","release":null,"downloaded":false,"noticed":null,"handedOut":null}"#,
    )
    .unwrap();
    assert_eq!(record.one_click_failed, None);
}

#[test]
fn a_one_click_install_that_does_not_start_opens_for_the_player_next() {
    let fake = signed_in();
    fake.world().hand_out_to = Some(PathBuf::from(COPY));
    ready(&fake);
    let updates = one_click(&fake);
    fake.world().open_result = Some(Err("no runner".into()));
    assert!(matches!(
        updates.install(),
        Err(LauncherUpdateError::Install(_))
    ));
    assert_eq!(updates.view().not_installed, Some(InstallReturn::Failed));
    assert_eq!(updates.install().unwrap(), InstallStart::Opened);
    assert_eq!(fake.world().opened.len(), 1);
    assert_eq!(fake.world().opened_for_player, vec![PathBuf::from(COPY)]);
}

#[test]
fn a_declined_administrator_prompt_says_not_installed_and_offers_install_again() {
    let fake = signed_in();
    let updates = ready(&fake);
    let removals = fake.world().kept.len();
    fake.world().open_result = Some(Ok(InstallStart::Declined));
    assert_eq!(updates.install().unwrap(), InstallStart::Declined);
    let view = updates.view();
    assert!(view.ready && !view.notice && !view.opened);
    assert_eq!(
        (view.not_installed, view.problem),
        (Some(InstallReturn::Cancelled), None)
    );
    assert_eq!(
        fake.world().views.last().map(|view| view.not_installed),
        Some(Some(InstallReturn::Cancelled)),
        "the open screens hear it"
    );
    let record = fake.world().record.clone().unwrap();
    assert!(
        record.downloaded && record.release.is_some(),
        "download kept"
    );
    assert_eq!(record.one_click_failed, None);
    assert_eq!(fake.world().kept.len(), removals, "nothing removed");
    assert_eq!(updates.next_step(NOW), None, "nothing to download again");

    let view = updates.later("0.1.0-alpha.10");
    assert_eq!(view.not_installed, None, "shown once");
    assert!(view.ready);

    assert_eq!(updates.install().unwrap(), InstallStart::Replacing);
    assert_eq!(fake.world().opened.len(), 2);
    let view = updates.view();
    assert_eq!((view.not_installed, view.problem), (None, None));
}

#[test]
fn a_declined_prompt_keeps_the_one_click_install() {
    let fake = signed_in();
    fake.world().hand_out_to = Some(PathBuf::from(COPY));
    ready(&fake);
    let updates = one_click(&fake);
    fake.world().open_result = Some(Ok(InstallStart::Declined));
    assert_eq!(updates.install().unwrap(), InstallStart::Declined);
    assert_eq!(updates.view().not_installed, Some(InstallReturn::Cancelled));
    assert_eq!(fake.world().record.clone().unwrap().one_click_failed, None);
    assert_eq!(updates.install().unwrap(), InstallStart::Replacing);
    assert_eq!(fake.world().opened.len(), 2, "one click again");
    assert!(fake.world().opened_for_player.is_empty());
}

#[test]
fn an_installer_that_does_not_start_says_failed_and_offers_install_again() {
    let fake = signed_in();
    let updates = ready(&fake);
    fake.world().open_result = Some(Err("no setup".into()));
    assert!(matches!(
        updates.install(),
        Err(LauncherUpdateError::Install(_))
    ));
    let view = updates.view();
    assert!(view.ready && !view.notice);
    assert_eq!(
        (view.not_installed, view.problem),
        (
            Some(InstallReturn::Failed),
            Some(LauncherUpdateProblem::Install)
        )
    );
    assert_eq!(fake.world().record.clone().unwrap().one_click_failed, None);

    assert_eq!(updates.install().unwrap(), InstallStart::Replacing);
    assert_eq!(fake.world().opened.len(), 2, "the same installer again");
    let view = updates.view();
    assert_eq!((view.not_installed, view.problem), (None, None));
}
