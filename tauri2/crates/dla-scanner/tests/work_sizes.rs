//! What a work takes on the disk (ADR 0124), against real folders and the
//! real library database.

use std::{
    cell::Cell,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use dla_application::{
    installation::InstallationStore,
    maintenance::LibraryMaintenanceStore,
    package_preparation::PackagePreparationStore,
    work_sizes::{WorkFolders, WorkSizeService, WorkSizeStore},
};
use dla_domain::{
    installation::{
        ContentItem, InferenceConfidence, Installation, InstallationDetection, InstallationId,
        InstallationOverrides, InstallationPlatform, InstallationStatus, MediaType, RelativePath,
    },
    package::{
        ArchiveRetentionPolicy, PackageSourceSet, PackageSourceSetKind,
        PreparedPackageInstallation, SourceArtifact, SourceArtifactKind,
    },
    scanner::ScanEntryId,
};
use dla_scanner::DesktopWorkFolders;
use dla_sqlite::SqliteLibraryStore;
use tempfile::{TempDir, tempdir};

const NOW: &str = "2026-12-24T00:00:00Z";

struct Library {
    folder: TempDir,
    store: Arc<SqliteLibraryStore>,
    sizes: WorkSizeService,
}

fn id(work: &str) -> InstallationId {
    InstallationId(work.to_owned())
}

impl Library {
    fn new() -> Self {
        let folder = tempdir().expect("folder");
        let database = folder.path().join(".library.sqlite");
        let store = Arc::new(SqliteLibraryStore::open(&database).expect("library"));
        Self {
            folder,
            sizes: WorkSizeService::new(
                store.clone(),
                store.clone(),
                store.clone(),
                Arc::new(DesktopWorkFolders),
            ),
            store,
        }
    }

    fn path(&self, inside: &str) -> PathBuf {
        self.folder.path().join(inside)
    }

    fn write(&self, file: &str, bytes: usize) {
        let file = self.path(file);
        fs::create_dir_all(file.parent().expect("parent")).expect("folders");
        fs::write(file, vec![1_u8; bytes]).expect("file");
    }

    /// A work added from a folder, by the files a scan found of it.
    fn add(&self, work: &str, files: &[&str]) {
        self.store
            .create(&Installation {
                id: id(work),
                scan_root_id: None,
                root_path: self.folder.path().to_str().expect("root").to_owned(),
                platform: InstallationPlatform::Linux,
                status: InstallationStatus::NeedsReview,
                detection: InstallationDetection {
                    source_scan_session_id: None,
                    catalog_identity: None,
                    suggested_status: InstallationStatus::NeedsReview,
                    content_items: files
                        .iter()
                        .map(|file| ContentItem {
                            relative_path: RelativePath::parse(*file).expect("path"),
                            path_key: (*file).to_owned(),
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
                discovered_at: NOW.to_owned(),
                updated_at: NOW.to_owned(),
            })
            .expect("work");
    }

    fn unpack(&self, work: &str, folder: &str, prepared_at: &str) {
        self.store
            .save_prepared_package(&PreparedPackageInstallation {
                installation_id: id(work),
                destination_root: self.path(folder).to_str().expect("root").to_owned(),
                content_root: None,
                preferred_action: None,
                source_set: PackageSourceSet {
                    kind: PackageSourceSetKind::SingleArchive,
                    volumes: vec![SourceArtifact {
                        scan_entry_id: ScanEntryId("entry".to_owned()),
                        kind: SourceArtifactKind::Archive,
                        relative_path: RelativePath::parse("work.zip").expect("path"),
                        size_bytes: None,
                        sha256: None,
                    }],
                },
                archive_retention: ArchiveRetentionPolicy::Keep,
                sources_deleted: false,
                source_cleanup_error: None,
                installed_file_count: 1,
                installed_bytes: 1,
                prepared_at: prepared_at.to_owned(),
                version: None,
                inner_unpack: None,
            })
            .expect("package");
    }

    /// Measures everything that waits and says which works those were.
    fn measure(&self) -> Vec<String> {
        let mut measured = Vec::new();
        for work in self.sizes.waiting().expect("waiting") {
            let size = self
                .sizes
                .measure(&work, &|| NOW.to_owned(), &|| true)
                .expect("measured");
            assert!(size.is_some());
            measured.push(work.installation_id.0);
        }
        measured.sort();
        measured
    }

    fn sizes(&self) -> Vec<(String, u64, u64)> {
        let mut sizes = self
            .sizes
            .read()
            .expect("sizes")
            .into_iter()
            .map(|size| (size.installation_id.0, size.files, size.bytes))
            .collect::<Vec<_>>();
        sizes.sort();
        sizes
    }
}

fn size(work: &str, files: u64, bytes: u64) -> (String, u64, u64) {
    (work.to_owned(), files, bytes)
}

#[test]
fn a_works_folder_is_counted_whole_and_its_neighbours_are_not() {
    let library = Library::new();
    library.write("Album/disc/track.ogg", 100);
    library.write("Album/notes/readme.txt", 20);
    library.write("loose.ogg", 7);
    library.write("someone elses.ogg", 5_000);
    library.add("album", &["Album/disc/track.ogg"]);
    library.add("loose", &["loose.ogg"]);

    assert_eq!(library.sizes(), []);
    assert_eq!(library.measure(), ["album", "loose"]);
    assert_eq!(
        library.sizes(),
        [size("album", 2, 120), size("loose", 1, 7)]
    );
    assert_eq!(library.measure(), [""; 0]);
}

#[cfg(unix)]
#[test]
fn links_out_of_the_folder_are_not_followed_and_a_linked_work_folder_is() {
    use std::os::unix::fs::symlink;

    let library = Library::new();
    library.write("Elsewhere/huge.bin", 9_000);
    library.write("Real/track.ogg", 11);
    symlink(library.path("Elsewhere"), library.path("Real/folder")).expect("link");
    symlink(
        library.path("Elsewhere/huge.bin"),
        library.path("Real/file"),
    )
    .expect("link");
    symlink(library.path("Real"), library.path("Real/itself")).expect("link");
    symlink(library.path("Real"), library.path("Work")).expect("link");
    library.add("work", &["Work/track.ogg"]);

    library.measure();
    assert_eq!(library.sizes(), [size("work", 1, 11)]);
}

#[test]
fn a_work_whose_folder_is_gone_has_no_size_until_it_is_back() {
    let library = Library::new();
    library.write("Album/track.ogg", 100);
    library.add("album", &["Album/track.ogg"]);
    library.add("never there", &["Nowhere/track.ogg"]);
    assert_eq!(library.measure(), ["album"]);

    fs::rename(library.path("Album"), library.path("away")).expect("away");
    assert_eq!(library.sizes(), []);
    assert_eq!(library.measure(), [""; 0]);
    fs::rename(library.path("away"), library.path("Album")).expect("back");
    assert_eq!(library.sizes(), [size("album", 1, 100)]);
    assert_eq!(library.measure(), [""; 0]);

    let gone = library.path("Nowhere");
    assert_eq!(
        DesktopWorkFolders.measure(gone.to_str().expect("path"), &|| true),
        Ok(None)
    );
}

#[test]
fn a_work_is_measured_again_only_after_something_changed_its_folder() {
    let library = Library::new();
    library.write("Album/track.ogg", 100);
    library.write("Other/track.ogg", 1);
    library.add("album", &["Album/track.ogg"]);
    library.add("other", &["Other/track.ogg"]);
    library.measure();

    library.write("Album/added.ogg", 50);
    assert_eq!(library.measure(), [""; 0]);
    library.sizes.changing(&id("album")).expect("marked");
    // The size of before stays until the new one is there.
    assert_eq!(library.sizes()[0], size("album", 1, 100));
    assert_eq!(library.measure(), ["album"]);
    assert_eq!(library.sizes()[0], size("album", 2, 150));

    // An update unpacks into a folder of its own; a repair into the same one.
    library.write("New/game.bin", 30);
    library.unpack("album", "New", "2026-12-24T01:00:00Z");
    assert_eq!(library.sizes(), [size("other", 1, 1)]);
    assert_eq!(library.measure(), ["album"]);
    assert_eq!(library.sizes()[0], size("album", 1, 30));
    library.unpack("album", "New", "2026-12-24T02:00:00Z");
    assert_eq!(library.measure(), ["album"]);
}

#[test]
fn a_measurement_that_is_stopped_or_overtaken_by_a_change_keeps_nothing() {
    let library = Library::new();
    library.write("Album/track.ogg", 100);
    library.add("album", &["Album/track.ogg"]);
    let work = library.sizes.waiting().expect("waiting").remove(0);
    let now = || NOW.to_owned();

    let stopped = library.sizes.measure(&work, &now, &|| false).expect("ran");
    assert_eq!(stopped, None);

    let asked = Cell::new(0);
    let overtaken = library
        .sizes
        .measure(&work, &now, &|| {
            asked.set(asked.get() + 1);
            if asked.get() == 2 {
                library.sizes.changing(&id("album")).expect("marked");
            }
            true
        })
        .expect("ran");
    assert_eq!(overtaken, None);
    assert!(library.store.list_sizes().expect("kept").is_empty());
    assert_eq!(library.measure(), ["album"]);
}

#[test]
fn a_work_taken_out_of_the_library_takes_its_size_along() {
    let library = Library::new();
    library.write("Album/track.ogg", 100);
    library.add("album", &["Album/track.ogg"]);
    let work = library.sizes.waiting().expect("waiting").remove(0);
    library.measure();

    // A measured size is nothing of the player's that would keep the work.
    assert!(
        library
            .store
            .remove_unused_reading(&id("album"))
            .expect("removed")
    );
    assert!(library.store.list_sizes().expect("kept").is_empty());
    let late = library.sizes.measure(&work, &|| NOW.to_owned(), &|| true);
    assert_eq!(late.expect("ran"), None);
    assert!(Path::new(&work.path).exists());
}
