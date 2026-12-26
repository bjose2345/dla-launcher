//! What each work takes on the disk (ADR 0124). A work's folder is measured
//! once, and again only after the launcher changed something in it.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use dla_domain::{
    installation::{Installation, InstallationId},
    library::WorkSize,
    package::PreparedPackageInstallation,
};
use thiserror::Error;

use crate::{
    installation::{InstallationLibraryError, InstallationStore},
    package_preparation::{PackagePreparationError, PackagePreparationStore},
};

#[derive(Debug, Error)]
pub enum WorkSizeError {
    #[error("work size persistence failed: {0}")]
    Persistence(String),
    #[error("the folder of the work could not be measured: {0}")]
    Folder(String),
    #[error(transparent)]
    Library(#[from] InstallationLibraryError),
    #[error(transparent)]
    Preparation(#[from] PackagePreparationError),
}

/// A size as it is kept, with what it was measured on.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeptSize {
    pub size: WorkSize,
    pub folder: String,
    pub package_prepared_at: Option<String>,
    /// The launcher changed files in the folder since.
    pub changed: bool,
}

pub trait WorkSizeStore: Send + Sync {
    fn list_sizes(&self) -> Result<Vec<KeptSize>, WorkSizeError>;

    /// Keeps the size as measured now. False once the Library no longer has
    /// the work.
    fn save_size(&self, size: &KeptSize) -> Result<bool, WorkSizeError>;

    fn mark_size_changed(&self, installation_id: &InstallationId) -> Result<(), WorkSizeError>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FolderSize {
    pub bytes: u64,
    pub files: u64,
}

pub trait WorkFolders: Send + Sync {
    fn exists(&self, path: &str) -> bool;

    /// The files below `path` and what they hold together, without following
    /// a link out of it. `keep_on` is asked often and may rest; `None` once
    /// it says no, or when the folder went away.
    fn measure(&self, path: &str, keep_on: &dyn Fn() -> bool)
    -> Result<Option<FolderSize>, String>;
}

/// A work whose folder waits to be measured.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkFolder {
    pub installation_id: InstallationId,
    pub path: String,
    pub package_prepared_at: Option<String>,
}

impl WorkFolder {
    /// None for a package that is not unpacked: there is no work to measure
    /// yet, only its archive.
    pub(crate) fn of(
        installation: &Installation,
        prepared: Option<&PreparedPackageInstallation>,
    ) -> Option<Self> {
        let path = match prepared {
            Some(prepared) => prepared.destination_root.clone(),
            None if installation.detection.package_inspection.is_some() => return None,
            None => {
                let inside = match installation.added_folder() {
                    Some(folder) => folder,
                    None => installation
                        .detection
                        .content_items
                        .first()?
                        .relative_path
                        .as_str(),
                };
                inside
                    .split('/')
                    .filter(|part| !part.is_empty())
                    .fold(PathBuf::from(&installation.root_path), |path, part| {
                        path.join(part)
                    })
                    .to_string_lossy()
                    .into_owned()
            }
        };
        Some(Self {
            installation_id: installation.id.clone(),
            path,
            package_prepared_at: prepared.map(|prepared| prepared.prepared_at.clone()),
        })
    }

    fn is_of(&self, kept: &KeptSize) -> bool {
        kept.folder == self.path && kept.package_prepared_at == self.package_prepared_at
    }
}

struct Measuring {
    installation_id: InstallationId,
    changed: bool,
}

pub struct WorkSizeService {
    installations: Arc<dyn InstallationStore>,
    preparations: Arc<dyn PackagePreparationStore>,
    store: Arc<dyn WorkSizeStore>,
    folders: Arc<dyn WorkFolders>,
    /// Held while a size is saved or marked, so that a change during a
    /// measurement is never lost behind its result.
    measuring: Mutex<Option<Measuring>>,
}

impl WorkSizeService {
    pub fn new(
        installations: Arc<dyn InstallationStore>,
        preparations: Arc<dyn PackagePreparationStore>,
        store: Arc<dyn WorkSizeStore>,
        folders: Arc<dyn WorkFolders>,
    ) -> Self {
        Self {
            installations,
            preparations,
            store,
            folders,
            measuring: Mutex::new(None),
        }
    }

    /// The size of every work that was measured. One whose folder is not
    /// there has none.
    pub fn read(&self) -> Result<Vec<WorkSize>, WorkSizeError> {
        let mut kept = self.kept()?;
        Ok(self
            .works()?
            .into_iter()
            .filter_map(|work| {
                kept.remove(&work.installation_id)
                    .filter(|kept| work.is_of(kept) && self.folders.exists(&work.path))
            })
            .map(|kept| kept.size)
            .collect())
    }

    /// The works to measure: never measured, unpacked again or changed
    /// since. One whose folder is not there waits for its return.
    pub fn waiting(&self) -> Result<Vec<WorkFolder>, WorkSizeError> {
        let kept = self.kept()?;
        Ok(self
            .works()?
            .into_iter()
            .filter(|work| {
                !kept
                    .get(&work.installation_id)
                    .is_some_and(|kept| work.is_of(kept) && !kept.changed)
                    && self.folders.exists(&work.path)
            })
            .collect())
    }

    /// Measures one work and keeps the answer. `None` when `keep_on` said no
    /// or the folder changed meanwhile: it waits as before.
    pub fn measure(
        &self,
        work: &WorkFolder,
        now: &dyn Fn() -> String,
        keep_on: &dyn Fn() -> bool,
    ) -> Result<Option<WorkSize>, WorkSizeError> {
        *self.lock() = Some(Measuring {
            installation_id: work.installation_id.clone(),
            changed: false,
        });
        let measured = self.folders.measure(&work.path, &|| {
            !self.changed_meanwhile(&self.lock()) && keep_on()
        });
        let still_free = keep_on();
        let mut measuring = self.lock();
        let changed = self.changed_meanwhile(&measuring);
        *measuring = None;
        let Some(FolderSize { bytes, files }) = measured
            .map_err(WorkSizeError::Folder)?
            .filter(|_| still_free && !changed)
        else {
            return Ok(None);
        };
        let kept = KeptSize {
            size: WorkSize {
                installation_id: work.installation_id.clone(),
                bytes,
                files,
                measured_at: now(),
            },
            folder: work.path.clone(),
            package_prepared_at: work.package_prepared_at.clone(),
            changed: false,
        };
        Ok(self.store.save_size(&kept)?.then_some(kept.size))
    }

    /// Something is about to change files in the work's folder.
    pub fn changing(&self, installation_id: &InstallationId) -> Result<(), WorkSizeError> {
        let mut measuring = self.lock();
        if let Some(measuring) = measuring
            .as_mut()
            .filter(|measuring| measuring.installation_id == *installation_id)
        {
            measuring.changed = true;
        }
        self.store.mark_size_changed(installation_id)
    }

    fn changed_meanwhile(&self, measuring: &Option<Measuring>) -> bool {
        measuring.as_ref().is_none_or(|measuring| measuring.changed)
    }

    fn kept(&self) -> Result<HashMap<InstallationId, KeptSize>, WorkSizeError> {
        Ok(self
            .store
            .list_sizes()?
            .into_iter()
            .map(|kept| (kept.size.installation_id.clone(), kept))
            .collect())
    }

    fn works(&self) -> Result<Vec<WorkFolder>, WorkSizeError> {
        let installations = self.installations.list()?;
        let ids = installations
            .iter()
            .map(|installation| installation.id.clone())
            .collect::<Vec<_>>();
        let prepared = self
            .preparations
            .read_prepared_packages(&ids)?
            .into_iter()
            .map(|prepared| (prepared.installation_id.clone(), prepared))
            .collect::<HashMap<_, _>>();
        Ok(installations
            .iter()
            .filter_map(|installation| WorkFolder::of(installation, prepared.get(&installation.id)))
            .collect())
    }

    fn lock(&self) -> MutexGuard<'_, Option<Measuring>> {
        self.measuring
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}
