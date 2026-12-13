//! Whether a folder changed since its last complete library scan, so that a
//! look the launcher takes by itself writes nothing when nothing changed
//! (ADR 0090).

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use dla_domain::scanner::{DiscoveredEntry, ScanEntryKind, ScanOptions, ScanRootId, ScanSessionId};

use crate::scanner::{
    FilesystemScanObserver, FilesystemScanRequest, FilesystemScanner, ScanCancellation,
    ScanSourceIssue, ScannerError,
};

/// An entry as a scan saw it: what decides whether the folder changed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ListedEntry {
    pub path_key: String,
    pub kind: ScanEntryKind,
    pub size: Option<String>,
    pub modified_at: Option<String>,
}

pub trait CompletedScanListing: Send + Sync {
    /// The entries the root's newest complete library scan saw, as it saw
    /// them, or `None` when no library scan of the root completed.
    fn read_completed_listing(
        &self,
        root_id: &ScanRootId,
    ) -> Result<Option<Vec<ListedEntry>>, ScannerError>;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScanChangeRequest {
    pub root_id: ScanRootId,
    pub access_handle: String,
    pub options: ScanOptions,
}

pub struct ScanChangeService {
    filesystem: Arc<dyn FilesystemScanner>,
    listing: Arc<dyn CompletedScanListing>,
}

impl ScanChangeService {
    pub fn new(
        filesystem: Arc<dyn FilesystemScanner>,
        listing: Arc<dyn CompletedScanListing>,
    ) -> Self {
        Self {
            filesystem,
            listing,
        }
    }

    /// Walks the folder as a scan would, reading no file, and compares what
    /// it finds with the root's newest complete library scan. A file or
    /// folder added or removed counts, as does a file with another size or
    /// time of change, and a root no library scan completed. A folder's own
    /// time does not count: it moves when an entry inside is added or
    /// removed, even one removed again. Problems a scan would only report,
    /// such as a link it does not follow, do not count: a scan records no
    /// entry for them either. The catalog a scan was read against is not
    /// recorded, so a changed catalog is not seen here.
    pub fn changed(
        &self,
        request: &ScanChangeRequest,
        cancellation: &dyn ScanCancellation,
    ) -> Result<bool, ScannerError> {
        let Some(listed) = self.listing.read_completed_listing(&request.root_id)? else {
            return Ok(true);
        };
        let walked = WalkedEntries::default();
        self.filesystem.scan(
            &FilesystemScanRequest {
                // No session exists for a check; the walk reads the handle
                // and the options only.
                session_id: ScanSessionId(String::new()),
                root_id: request.root_id.clone(),
                access_handle: request.access_handle.clone(),
                options: request.options.clone(),
            },
            &walked,
            cancellation,
        )?;
        if cancellation.is_cancelled() {
            return Err(ScannerError::Cancelled);
        }
        let walked = walked
            .entries
            .into_inner()
            .map_err(|error| ScannerError::Filesystem(error.to_string()))?;
        Ok(walked.len() != listed.len()
            || listed.iter().any(|entry| {
                walked
                    .get(&entry.path_key)
                    .is_none_or(|found| !entry.unchanged_in(found))
            }))
    }
}

impl ListedEntry {
    fn unchanged_in(&self, found: &ListedEntry) -> bool {
        self.kind == found.kind
            && (self.kind == ScanEntryKind::Directory
                || (self.size == found.size && self.modified_at == found.modified_at))
    }
}

#[derive(Default)]
struct WalkedEntries {
    entries: Mutex<HashMap<String, ListedEntry>>,
}

impl FilesystemScanObserver for WalkedEntries {
    fn counted(&self, _files: u64, _bytes: u64) -> Result<(), ScannerError> {
        Ok(())
    }

    fn discovered(&self, entry: DiscoveredEntry) -> Result<(), ScannerError> {
        let mut entries = self
            .entries
            .lock()
            .map_err(|error| ScannerError::Filesystem(error.to_string()))?;
        entries.insert(
            entry.path_key.clone(),
            ListedEntry {
                path_key: entry.path_key,
                kind: entry.kind,
                size: entry.size,
                modified_at: entry.modified_at,
            },
        );
        Ok(())
    }

    fn issue(&self, _issue: ScanSourceIssue) -> Result<(), ScannerError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use dla_domain::scanner::ScanCounters;

    use super::*;

    struct Folder {
        entries: Mutex<Vec<ListedEntry>>,
        walked: AtomicBool,
    }

    impl FilesystemScanner for Folder {
        fn scan(
            &self,
            _request: &FilesystemScanRequest,
            observer: &dyn FilesystemScanObserver,
            _cancellation: &dyn ScanCancellation,
        ) -> Result<ScanCounters, ScannerError> {
            self.walked.store(true, Ordering::SeqCst);
            observer.issue(ScanSourceIssue {
                relative_path: Some("link".to_owned()),
                code: dla_domain::scanner::ScanIssueCode::UnsupportedEntry,
                message: "symbolic links are excluded by the active scan policy".to_owned(),
                recoverable: true,
            })?;
            for entry in self.entries.lock().expect("folder").iter() {
                observer.discovered(DiscoveredEntry {
                    relative_path: entry.path_key.clone(),
                    path_key: entry.path_key.clone(),
                    kind: entry.kind,
                    extension: String::new(),
                    size: entry.size.clone(),
                    modified_at: entry.modified_at.clone(),
                })?;
            }
            Ok(ScanCounters::default())
        }
    }

    struct Listing(Option<Vec<ListedEntry>>);

    impl CompletedScanListing for Listing {
        fn read_completed_listing(
            &self,
            _root_id: &ScanRootId,
        ) -> Result<Option<Vec<ListedEntry>>, ScannerError> {
            Ok(self.0.clone())
        }
    }

    struct Cancelled(bool);

    impl ScanCancellation for Cancelled {
        fn is_cancelled(&self) -> bool {
            self.0
        }
    }

    fn file(path: &str, size: &str, modified_at: &str) -> ListedEntry {
        ListedEntry {
            path_key: path.to_owned(),
            kind: ScanEntryKind::File,
            size: Some(size.to_owned()),
            modified_at: Some(modified_at.to_owned()),
        }
    }

    fn directory(path: &str) -> ListedEntry {
        ListedEntry {
            path_key: path.to_owned(),
            kind: ScanEntryKind::Directory,
            size: None,
            modified_at: Some("2026-12-08T09:00:00Z".to_owned()),
        }
    }

    fn listed() -> Vec<ListedEntry> {
        vec![
            directory("rj01000001"),
            file("rj01000001/game.exe", "100", "2026-12-08T09:00:00Z"),
            file("rj01000002.zip", "2048", "2026-12-08T09:00:00Z"),
        ]
    }

    fn check(folder: Vec<ListedEntry>, listing: Option<Vec<ListedEntry>>) -> (bool, bool) {
        let folder = Arc::new(Folder {
            entries: Mutex::new(folder),
            walked: AtomicBool::new(false),
        });
        let service = ScanChangeService::new(folder.clone(), Arc::new(Listing(listing)));
        let changed = service
            .changed(
                &ScanChangeRequest {
                    root_id: ScanRootId("root-1".to_owned()),
                    access_handle: "handle".to_owned(),
                    options: ScanOptions::default(),
                },
                &Cancelled(false),
            )
            .expect("checked");
        (changed, folder.walked.load(Ordering::SeqCst))
    }

    #[test]
    fn an_unchanged_folder_has_not_changed() {
        assert_eq!(check(listed(), Some(listed())), (false, true));
    }

    #[test]
    fn a_file_added_removed_grown_or_touched_is_a_change() {
        let mut added = listed();
        added.push(file("rj01000003.zip", "10", "2026-12-08T10:00:00Z"));
        let mut removed = listed();
        removed.pop();
        let mut grown = listed();
        grown[2].size = Some("4096".to_owned());
        let mut touched = listed();
        touched[1].modified_at = Some("2026-12-08T10:00:00.5Z".to_owned());
        let mut retyped = listed();
        retyped[0].kind = ScanEntryKind::File;

        for folder in [added, removed, grown, touched, retyped] {
            assert_eq!(check(folder, Some(listed())), (true, true));
        }
    }

    #[test]
    fn a_folders_own_time_is_no_change() {
        let mut touched = listed();
        touched[0].modified_at = Some("2026-12-08T10:00:00Z".to_owned());

        assert_eq!(check(touched, Some(listed())), (false, true));
    }

    #[test]
    fn a_folder_no_library_scan_completed_has_changed_without_a_walk() {
        assert_eq!(check(listed(), None), (true, false));
    }

    #[test]
    fn a_check_stopped_part_way_says_so() {
        let service = ScanChangeService::new(
            Arc::new(Folder {
                entries: Mutex::new(listed()),
                walked: AtomicBool::new(false),
            }),
            Arc::new(Listing(Some(listed()))),
        );
        let stopped = service.changed(
            &ScanChangeRequest {
                root_id: ScanRootId("root-1".to_owned()),
                access_handle: "handle".to_owned(),
                options: ScanOptions::default(),
            },
            &Cancelled(true),
        );
        assert!(matches!(stopped, Err(ScannerError::Cancelled)));
    }
}
