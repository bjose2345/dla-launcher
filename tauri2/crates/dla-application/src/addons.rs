//! Add-on works (ADR 0106): downloadable content and patches that need their
//! base work. The catalog's relations say which work needs which; the Library
//! is joined to them by work code each time a screen or Install asks, and
//! nothing of the catalog is kept in the Library.

mod place;
mod published;

use std::{
    collections::{BTreeSet, HashMap, HashSet, hash_map::Entry},
    sync::{Arc, Mutex},
};

use dla_domain::{
    CatalogRelation, CatalogWork,
    addon::{
        RELATIONS_THAT_NEED_THE_BASE, ReadmeRank, base_relation_type, needs_its_base, readme_rank,
    },
    delivery::DeliveryStatus,
    installation::{InstallationId, RelativePath},
};
use serde::Serialize;
use thiserror::Error;

pub(crate) use self::place::Found;
pub use self::place::{
    AddonFolder, AddonFolders, AddonPlace, AddonPlaceReason, AddonPlaceTools, PackedGames,
};
pub use self::published::{MarkedFiles, PartMark, PlaceIgnored, PublishedPlaces};
use crate::{
    catalog::{CatalogError, CatalogReader},
    delivery::{DeliveryStore, newest_release},
    installation::InstallationStore,
    package_preparation::PackagePreparationStore,
    scan_findings::{AddonBase, AddonBases, InstallTurn, WorkOnThisPc},
    start_program::StartFiles,
};

/// The catalog's relations between works, one row for each relation as the
/// catalog has it, so a pair related in two ways keeps both.
pub trait WorkRelationReader: Send + Sync {
    /// Every relation in which one of `work_codes` is the parent or the
    /// child.
    fn read_work_relations(
        &self,
        work_codes: &[String],
    ) -> Result<Vec<CatalogRelation>, CatalogError>;
}

/// Installs queued or running apart from the downloads, such as archives
/// the Scanner found (ADR 0107), so a base installing there counts as one
/// being installed.
pub trait InstallsUnderWay: Send + Sync {
    fn installing(&self, work_code: &str) -> bool;
}

/// Whether a work is an add-on, which starts nothing by itself.
pub trait AddonWorks: Send + Sync {
    /// False when the catalog cannot answer, so the work is kept as any
    /// other.
    fn needs_a_base(&self, work_code: &str) -> bool;
}

#[derive(Debug, Error)]
pub enum AddonError {
    #[error(transparent)]
    Catalog(#[from] CatalogError),
    #[error("the library could not be read: {0}")]
    Library(String),
}

impl AddonError {
    fn library(error: impl std::fmt::Display) -> Self {
        Self::Library(error.to_string())
    }
}

/// The base an add-on needs, named for the screens.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddonWork {
    pub code: String,
    pub title: String,
    pub title_english: String,
    /// The relation through which the add-on needs this work, as
    /// `RELATIONS_THAT_NEED_THE_BASE` writes it: what the add-on is.
    pub relation_type: String,
    pub thumbnail_urls: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledAddon {
    pub code: String,
    pub title: String,
    pub title_english: String,
    pub thumbnail_urls: Vec<String>,
    pub installation_id: InstallationId,
}

/// What a work's page says about add-ons.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkAddons {
    /// The work this one needs, when it is an add-on.
    pub base: Option<AddonWork>,
    /// Its own add-ons that the Library has installed.
    pub installed_addons: Vec<InstalledAddon>,
    /// The codes of its related works, by any relation, that the Library has
    /// installed.
    pub installed_related: Vec<String>,
}

/// A Library entry whose work is an add-on, with the work it needs.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryAddon {
    pub installation_id: InstallationId,
    pub work_code: String,
    pub base: AddonWork,
}

/// An add-on among the works a screen asked about, with the work it needs.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddonNeed {
    pub work_code: String,
    pub base: AddonWork,
    pub base_state: AddonBaseState,
}

/// Where the base of an add-on stands in the Library. Only an installed base
/// lets its add-on be added (ADR 0106).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AddonBaseState {
    /// An entry of the base has its files in place, in any state: a folder
    /// or file that was added, or an archive that is unpacked.
    Installed,
    /// Not installed, and a download of the base is queued or running.
    Installing,
    /// The Library has an entry of the base whose files are not in place.
    NotInstalled,
    /// The Library has no entry of the base.
    Missing,
}

/// The question asked before an add-on is installed while its base is not
/// installed and nothing installs it (ADR 0107).
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddonInstallQuestion {
    pub base: AddonWork,
    /// Not installed or missing: whether the Library has an entry of it.
    pub base_state: AddonBaseState,
    /// The catalog lists a complete release of the base, or a download of
    /// it stopped and can go on, so the Archive can give it. Whether the
    /// member may download it is known only on trying.
    pub base_available: bool,
    /// Where "Install both" gets the base.
    pub base_source: BaseSource,
    /// How the base is installed from this PC, when that is its source.
    pub base_on_this_pc: Option<WorkOnThisPc>,
}

/// Where "Install both" gets the base of an add-on (ADR 0107).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BaseSource {
    ThisPc,
    Archive,
    /// Neither: the base is added to the Library first.
    Nowhere,
}

/// Where "Install both" gets a base that is not installed: this PC when
/// what is here is not older than what the Archive has, otherwise the
/// Archive, and an older copy here when the Archive cannot give it.
pub fn base_source(on_this_pc: Option<&WorkOnThisPc>, archive: bool) -> BaseSource {
    match on_this_pc.filter(|here| here.installable()) {
        Some(here) if here.pending_present() || here.archive_newer.is_none() => BaseSource::ThisPc,
        _ if archive => BaseSource::Archive,
        Some(_) => BaseSource::ThisPc,
        None => BaseSource::Nowhere,
    }
}

pub struct AddonService {
    relations: Arc<dyn WorkRelationReader>,
    catalog: Arc<dyn CatalogReader>,
    installations: Arc<dyn InstallationStore>,
    preparations: Arc<dyn PackagePreparationStore>,
    jobs: Option<Arc<dyn DeliveryStore>>,
    files: Option<Arc<dyn StartFiles>>,
    under_way: Option<Arc<dyn InstallsUnderWay>>,
    place_tools: Option<AddonPlaceTools>,
    published: Option<Arc<dyn PublishedPlaces>>,
    parts: Mutex<HashMap<InstallationId, place::LookedAt>>,
}

impl AddonService {
    pub fn new(
        relations: Arc<dyn WorkRelationReader>,
        catalog: Arc<dyn CatalogReader>,
        installations: Arc<dyn InstallationStore>,
        preparations: Arc<dyn PackagePreparationStore>,
    ) -> Self {
        Self {
            relations,
            catalog,
            installations,
            preparations,
            jobs: None,
            files: None,
            under_way: None,
            place_tools: None,
            published: None,
            parts: Mutex::default(),
        }
    }

    pub fn with_installs_under_way(mut self, under_way: Arc<dyn InstallsUnderWay>) -> Self {
        self.under_way = Some(under_way);
        self
    }

    pub fn with_jobs(mut self, jobs: Arc<dyn DeliveryStore>) -> Self {
        self.jobs = Some(jobs);
        self
    }

    pub fn with_start_files(mut self, files: Arc<dyn StartFiles>) -> Self {
        self.files = Some(files);
        self
    }

    /// What reads the folders of an add-on and its base, for the systems
    /// that show them.
    pub fn with_place_tools(mut self, tools: AddonPlaceTools) -> Self {
        self.place_tools = Some(tools);
        self
    }

    /// The places published for add-ons, used where the launcher's own rule
    /// says less.
    pub fn with_published_places(mut self, places: Arc<dyn PublishedPlaces>) -> Self {
        self.published = Some(places);
        self
    }

    /// The work `work_code` needs, when it is an add-on: of the parents of
    /// its relations that need the base, the first by code. Only the work's
    /// own relations count, so a base that is itself an add-on is named as
    /// it is, and its own page says what it needs in turn.
    pub fn base_of(&self, work_code: &str) -> Result<Option<String>, AddonError> {
        Ok(self.base_relation(work_code)?.map(|base| base.code))
    }

    fn base_relation(&self, work_code: &str) -> Result<Option<BaseRelation>, AddonError> {
        let code = work_code.trim();
        if code.is_empty() {
            return Ok(None);
        }
        let relations = self.relations.read_work_relations(&[code.to_owned()])?;
        Ok(bases(&relations).remove(&code.to_lowercase()))
    }

    /// Of `work_codes`, the add-ons, each with its base and where that base
    /// stands in the Library.
    pub fn needs(&self, work_codes: &[String]) -> Result<Vec<AddonNeed>, AddonError> {
        let asked = work_codes
            .iter()
            .map(|code| code.trim())
            .filter(|code| !code.is_empty())
            .map(str::to_owned)
            .collect::<BTreeSet<_>>();
        if asked.is_empty() {
            return Ok(Vec::new());
        }
        let bases = bases(
            &self
                .relations
                .read_work_relations(&asked.iter().cloned().collect::<Vec<_>>())?,
        );
        let found = asked
            .into_iter()
            .filter_map(|code| {
                let base = bases.get(&code.to_lowercase())?.clone();
                Some((code, base))
            })
            .collect::<Vec<_>>();
        if found.is_empty() {
            return Ok(Vec::new());
        }
        let codes = found
            .iter()
            .map(|(_, base)| base.code.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let states = self.base_states(&codes)?;
        let works = self.works(&codes)?;
        Ok(found
            .into_iter()
            .map(|(work_code, base)| AddonNeed {
                base_state: states
                    .get(&base.code.to_lowercase())
                    .copied()
                    .unwrap_or(AddonBaseState::Missing),
                base: addon_work(&base, works.get(&base.code.to_lowercase())),
                work_code,
            })
            .collect())
    }

    pub fn work(&self, work_code: &str) -> Result<WorkAddons, AddonError> {
        let code = work_code.trim();
        if code.is_empty() {
            return Ok(WorkAddons::default());
        }
        let own = self.relations.read_work_relations(&[code.to_owned()])?;
        let base = bases(&own).remove(&code.to_lowercase());
        let parents = own
            .iter()
            .filter(|relation| relation.child_work_code.eq_ignore_ascii_case(code))
            .map(|relation| relation.parent_work_code.clone())
            .collect::<BTreeSet<_>>();
        let siblings = if parents.is_empty() {
            Vec::new()
        } else {
            self.relations
                .read_work_relations(&parents.iter().cloned().collect::<Vec<_>>())?
        };
        let mut related = BTreeSet::new();
        for relation in &own {
            related.insert(relation.parent_work_code.clone());
            related.insert(relation.child_work_code.clone());
        }
        related.extend(
            siblings
                .iter()
                .filter(|relation| parents.contains(&relation.parent_work_code))
                .map(|relation| relation.child_work_code.clone()),
        );
        related.retain(|other| !other.eq_ignore_ascii_case(code));
        if related.is_empty() {
            return Ok(WorkAddons::default());
        }
        let installed = self.installed()?;
        let installed_related = related
            .iter()
            .filter(|other| installed.contains_key(&other.to_lowercase()))
            .cloned()
            .collect::<Vec<_>>();
        let addons = own
            .iter()
            .filter(|relation| {
                relation.parent_work_code.eq_ignore_ascii_case(code)
                    && needs_its_base(&relation.relation_type_code)
            })
            .map(|relation| relation.child_work_code.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter_map(|addon| {
                let id = installed.get(&addon.to_lowercase())?.clone();
                Some((addon, id))
            })
            .collect::<Vec<_>>();
        let wanted = base
            .iter()
            .map(|base| base.code.clone())
            .chain(addons.iter().map(|(addon, _)| addon.clone()))
            .collect::<Vec<_>>();
        let works = self.works(&wanted)?;
        Ok(WorkAddons {
            base: base.map(|base| addon_work(&base, works.get(&base.code.to_lowercase()))),
            installed_addons: addons
                .into_iter()
                .map(|(code, installation_id)| {
                    let work = works.get(&code.to_lowercase());
                    InstalledAddon {
                        title: work.map(|work| work.title.clone()).unwrap_or_default(),
                        title_english: work
                            .map(|work| work.title_english.clone())
                            .unwrap_or_default(),
                        thumbnail_urls: work
                            .map(|work| work.thumbnail_urls.clone())
                            .unwrap_or_default(),
                        code,
                        installation_id,
                    }
                })
                .collect(),
            installed_related,
        })
    }

    /// Every Library entry, in any state, whose work is an add-on.
    pub fn library(&self) -> Result<Vec<LibraryAddon>, AddonError> {
        let installations = self.installations.list().map_err(AddonError::library)?;
        let codes = installations
            .iter()
            .filter_map(|installation| installation.effective_catalog_work_code())
            .map(str::to_owned)
            .collect::<BTreeSet<_>>();
        if codes.is_empty() {
            return Ok(Vec::new());
        }
        let bases = bases(
            &self
                .relations
                .read_work_relations(&codes.into_iter().collect::<Vec<_>>())?,
        );
        let entries = installations
            .into_iter()
            .filter_map(|installation| {
                let code = installation.effective_catalog_work_code()?.to_owned();
                let base = bases.get(&code.to_lowercase())?.clone();
                Some((installation.id, code, base))
            })
            .collect::<Vec<_>>();
        let works = self.works(
            &entries
                .iter()
                .map(|(_, _, base)| base.code.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>(),
        )?;
        Ok(entries
            .into_iter()
            .map(|(installation_id, work_code, base)| LibraryAddon {
                installation_id,
                work_code,
                base: addon_work(&base, works.get(&base.code.to_lowercase())),
            })
            .collect())
    }

    /// The question asked before `work_code` is installed, when it is an
    /// add-on whose base is not installed and is not being installed in
    /// either queue (ADR 0107). `on_this_pc` says what of the base can be
    /// installed from this PC, as [`crate::scan_findings::ScanFindingService::on_this_pc`] finds it.
    pub fn install_question(
        &self,
        work_code: &str,
        on_this_pc: &dyn Fn(&str) -> Option<WorkOnThisPc>,
    ) -> Result<Option<AddonInstallQuestion>, AddonError> {
        let Some(base) = self.base_relation(work_code)? else {
            return Ok(None);
        };
        let base_state = self
            .base_states(std::slice::from_ref(&base.code))?
            .remove(&base.code.to_lowercase())
            .unwrap_or(AddonBaseState::Missing);
        if matches!(
            base_state,
            AddonBaseState::Installed | AddonBaseState::Installing
        ) {
            return Ok(None);
        }
        let stopped = match &self.jobs {
            Some(jobs) => jobs
                .list_delivery_jobs()
                .map_err(AddonError::library)?
                .iter()
                .any(|job| {
                    job.work_code.eq_ignore_ascii_case(&base.code)
                        && matches!(job.status, DeliveryStatus::Paused | DeliveryStatus::Failed)
                }),
            None => false,
        };
        let detail = self.catalog.read(&base.code)?;
        let base_available = stopped
            || detail
                .as_ref()
                .is_some_and(|detail| newest_release(&detail.roms).is_ok());
        let here = on_this_pc(&base.code);
        let base_source = base_source(here.as_ref(), base_available);
        Ok(Some(AddonInstallQuestion {
            base: addon_work(&base, detail.as_ref().map(|detail| &detail.work)),
            base_state,
            base_available,
            base_source,
            base_on_this_pc: here.filter(|_| base_source == BaseSource::ThisPc),
        }))
    }

    /// Whether an install of `work_code` may unpack now (ADR 0107): a work
    /// that is no add-on, or whose base is installed, goes; one whose base
    /// is being installed in either queue waits; any other is refused. A
    /// base that waits in turn for this add-on, directly or through other
    /// bases being installed, would never come, so that add-on is refused.
    pub fn read_install_turn(&self, work_code: &str) -> Result<InstallTurn, AddonError> {
        let mut seen = HashSet::from([work_code.trim().to_lowercase()]);
        let Some(mut base) = self.base_of(work_code)? else {
            return Ok(InstallTurn::Go);
        };
        let mut first = true;
        loop {
            if !seen.insert(base.to_lowercase()) {
                return Ok(InstallTurn::NeedsBase);
            }
            let state = self
                .base_states(std::slice::from_ref(&base))?
                .remove(&base.to_lowercase())
                .unwrap_or(AddonBaseState::Missing);
            match state {
                AddonBaseState::Installing => {}
                AddonBaseState::Installed if first => return Ok(InstallTurn::Go),
                AddonBaseState::NotInstalled | AddonBaseState::Missing if first => {
                    return Ok(InstallTurn::NeedsBase);
                }
                _ => return Ok(InstallTurn::Wait),
            }
            first = false;
            match self.base_of(&base)? {
                Some(next) => base = next,
                None => return Ok(InstallTurn::Wait),
            }
        }
    }

    /// The readme of a Library entry: of the files the Library lists for it,
    /// the best by [`readme_rank`] that is a file in its folder. Answers with
    /// the folder and the file's path in it.
    pub fn readme(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Option<(String, RelativePath)>, AddonError> {
        let Some(installation) = self
            .installations
            .read(installation_id)
            .map_err(AddonError::library)?
        else {
            return Ok(None);
        };
        let prepared = self
            .preparations
            .read_prepared_package(installation_id)
            .map_err(AddonError::library)?;
        let root = prepared
            .as_ref()
            .map_or(installation.root_path.as_str(), |prepared| {
                prepared.destination_root.as_str()
            })
            .to_owned();
        let mut paths = installation
            .detection
            .content_items
            .iter()
            .map(|item| item.relative_path.as_str().to_owned())
            .collect::<Vec<_>>();
        let listed = prepared
            .as_ref()
            .filter(|prepared| prepared.inner_unpack.is_none())
            .and(installation.detection.package_inspection.as_ref())
            .and_then(|inspection| inspection.catalog_release.as_ref())
            .zip(installation.effective_catalog_work_code());
        if let Some((release, work)) = listed
            && let Some(contents) = self.catalog.read_rom_contents(work, release.rom_position)?
        {
            paths.extend(
                contents
                    .entries
                    .iter()
                    .filter(|entry| !entry.is_directory)
                    .map(|entry| entry.path.replace('\\', "/")),
            );
        }
        let mut ranked = paths
            .iter()
            .filter_map(|path| readme_rank(path))
            .collect::<Vec<ReadmeRank>>();
        ranked.sort();
        let found = ranked
            .iter()
            .filter_map(|rank| RelativePath::parse(rank.path()).ok())
            .find(|path| {
                self.files
                    .as_ref()
                    .is_none_or(|files| files.is_file(&root, path))
            });
        Ok(found.map(|path| (root, path)))
    }

    /// Where each of `bases` stands in the Library, by its code in lower case.
    fn base_states(&self, bases: &[String]) -> Result<HashMap<String, AddonBaseState>, AddonError> {
        let wanted = bases
            .iter()
            .map(|code| code.trim().to_lowercase())
            .filter(|code| !code.is_empty())
            .collect::<HashSet<_>>();
        if wanted.is_empty() {
            return Ok(HashMap::new());
        }
        let entries = self
            .installations
            .list()
            .map_err(AddonError::library)?
            .into_iter()
            .filter_map(|installation| {
                let code = installation.effective_catalog_work_code()?.to_lowercase();
                wanted.contains(&code).then_some((code, installation))
            })
            .collect::<Vec<_>>();
        let archives = entries
            .iter()
            .filter(|(_, installation)| installation.detection.package_inspection.is_some())
            .map(|(_, installation)| installation.id.clone())
            .collect::<Vec<_>>();
        let unpacked = if archives.is_empty() {
            HashSet::new()
        } else {
            self.preparations
                .read_prepared_packages(&archives)
                .map_err(AddonError::library)?
                .into_iter()
                .map(|prepared| prepared.installation_id)
                .collect::<HashSet<_>>()
        };
        let downloading = match &self.jobs {
            Some(jobs) => jobs
                .list_delivery_jobs()
                .map_err(AddonError::library)?
                .into_iter()
                .filter(|job| {
                    matches!(
                        job.status,
                        DeliveryStatus::Queued
                            | DeliveryStatus::Downloading
                            | DeliveryStatus::Installing
                    )
                })
                .map(|job| job.work_code.to_lowercase())
                .collect::<HashSet<_>>(),
            None => HashSet::new(),
        };
        Ok(wanted
            .into_iter()
            .map(|code| {
                let held = entries
                    .iter()
                    .filter(|(entry, _)| *entry == code)
                    .map(|(_, installation)| installation)
                    .collect::<Vec<_>>();
                let state = if held.iter().any(|installation| {
                    installation.detection.package_inspection.is_none()
                        || unpacked.contains(&installation.id)
                }) {
                    AddonBaseState::Installed
                } else if downloading.contains(&code)
                    || self
                        .under_way
                        .as_ref()
                        .is_some_and(|under_way| under_way.installing(&code))
                {
                    AddonBaseState::Installing
                } else if !held.is_empty() {
                    AddonBaseState::NotInstalled
                } else {
                    AddonBaseState::Missing
                };
                (code, state)
            })
            .collect())
    }

    /// The Library's installed entry of each work, by its code in lower case:
    /// reviewed, ready and, for a work from an archive, unpacked.
    fn installed(&self) -> Result<HashMap<String, InstallationId>, AddonError> {
        let installations = self.installations.list().map_err(AddonError::library)?;
        let ready = installations
            .iter()
            .filter(|installation| installation.reviewed_and_ready())
            .collect::<Vec<_>>();
        let archives = ready
            .iter()
            .filter(|installation| installation.detection.package_inspection.is_some())
            .map(|installation| installation.id.clone())
            .collect::<Vec<_>>();
        let unpacked = if archives.is_empty() {
            HashSet::new()
        } else {
            self.preparations
                .read_prepared_packages(&archives)
                .map_err(AddonError::library)?
                .into_iter()
                .map(|prepared| prepared.installation_id)
                .collect::<HashSet<_>>()
        };
        let mut installed = HashMap::new();
        for installation in ready {
            if installation.detection.package_inspection.is_some()
                && !unpacked.contains(&installation.id)
            {
                continue;
            }
            if let Some(code) = installation.effective_catalog_work_code() {
                installed
                    .entry(code.to_lowercase())
                    .or_insert_with(|| installation.id.clone());
            }
        }
        Ok(installed)
    }

    pub(crate) fn works(
        &self,
        codes: &[String],
    ) -> Result<HashMap<String, CatalogWork>, AddonError> {
        if codes.is_empty() {
            return Ok(HashMap::new());
        }
        Ok(self
            .catalog
            .read_works(codes)?
            .into_iter()
            .map(|work| (work.code.to_lowercase(), work))
            .collect())
    }
}

impl AddonWorks for AddonService {
    fn needs_a_base(&self, work_code: &str) -> bool {
        self.base_of(work_code).is_ok_and(|base| base.is_some())
    }
}

impl AddonBases for AddonService {
    fn bases_of(&self, work_codes: &[String]) -> Result<HashMap<String, AddonBase>, CatalogError> {
        let asked = work_codes
            .iter()
            .map(|code| code.trim().to_lowercase())
            .filter(|code| !code.is_empty())
            .collect::<HashSet<_>>();
        if asked.is_empty() {
            return Ok(HashMap::new());
        }
        let found = bases(&self.relations.read_work_relations(work_codes)?)
            .into_iter()
            .filter(|(addon, _)| asked.contains(addon))
            .collect::<HashMap<_, _>>();
        if found.is_empty() {
            return Ok(HashMap::new());
        }
        let states = self
            .base_states(
                &found
                    .values()
                    .map(|base| base.code.clone())
                    .collect::<Vec<_>>(),
            )
            .map_err(CatalogError::persistence)?;
        Ok(found
            .into_iter()
            .map(|(addon, base)| {
                let state = states.get(&base.code.to_lowercase());
                (
                    addon,
                    AddonBase {
                        code: base.code,
                        installed: state == Some(&AddonBaseState::Installed),
                        installing: state == Some(&AddonBaseState::Installing),
                    },
                )
            })
            .collect())
    }

    fn install_turn(&self, work_code: &str) -> InstallTurn {
        self.read_install_turn(work_code).unwrap_or(InstallTurn::Go)
    }
}

/// The base an add-on needs and the relation type through which it needs it.
#[derive(Clone, Debug, Eq, PartialEq)]
struct BaseRelation {
    code: String,
    relation_type: &'static str,
}

impl BaseRelation {
    /// The first base by code wins, and of two relations to the same base
    /// the type `RELATIONS_THAT_NEED_THE_BASE` lists first.
    fn rank(&self) -> (&str, usize) {
        (
            &self.code,
            RELATIONS_THAT_NEED_THE_BASE
                .iter()
                .position(|kind| *kind == self.relation_type)
                .unwrap_or(usize::MAX),
        )
    }
}

/// The base of each add-on among `relations`, by the add-on's code in lower
/// case: the first by code of its parents in relations that need the base.
/// A work related to itself is not its own base.
fn bases(relations: &[CatalogRelation]) -> HashMap<String, BaseRelation> {
    let mut bases = HashMap::<String, BaseRelation>::new();
    for relation in relations {
        let Some(relation_type) = base_relation_type(&relation.relation_type_code) else {
            continue;
        };
        if relation
            .parent_work_code
            .eq_ignore_ascii_case(&relation.child_work_code)
        {
            continue;
        }
        let found = BaseRelation {
            code: relation.parent_work_code.clone(),
            relation_type,
        };
        match bases.entry(relation.child_work_code.to_lowercase()) {
            Entry::Vacant(entry) => {
                entry.insert(found);
            }
            Entry::Occupied(mut entry) => {
                if found.rank() < entry.get().rank() {
                    entry.insert(found);
                }
            }
        }
    }
    bases
}

fn addon_work(base: &BaseRelation, work: Option<&CatalogWork>) -> AddonWork {
    AddonWork {
        code: work
            .map_or(base.code.as_str(), |work| work.code.as_str())
            .to_owned(),
        title: work.map(|work| work.title.clone()).unwrap_or_default(),
        title_english: work
            .map(|work| work.title_english.clone())
            .unwrap_or_default(),
        relation_type: base.relation_type.to_owned(),
        thumbnail_urls: work
            .map(|work| work.thumbnail_urls.clone())
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use dla_domain::{
        CatalogRom, CatalogRomContents, CatalogRomEntry, CatalogWorkDetail,
        delivery::{DeliveryJob, DeliveryJobId, DeliveryStatus},
        installation::{
            Installation, InstallationDetection, InstallationOverrides, InstallationStatus,
        },
        package::{CatalogPackageRelease, GameVersion, PreparedPackageInstallation},
    };

    mod place;

    use super::*;
    use crate::{
        catalog::{CatalogContext, CatalogContextQuery, CatalogPage, CatalogQuery},
        delivery::DeliveryError,
        installation::InstallationLibraryError,
        package_preparation::PackagePreparationError,
        scan_findings::{FoundCopy, PendingInstall},
        start_program::tests::{Files, archive},
    };

    fn relation(parent: &str, child: &str, kind: &str) -> CatalogRelation {
        CatalogRelation {
            parent_work_code: parent.to_owned(),
            child_work_code: child.to_owned(),
            relation_type_code: kind.to_owned(),
            relation_type_label: kind.to_owned(),
        }
    }

    struct Relations(Vec<CatalogRelation>);

    impl WorkRelationReader for Relations {
        fn read_work_relations(
            &self,
            work_codes: &[String],
        ) -> Result<Vec<CatalogRelation>, CatalogError> {
            let asked = |code: &str| {
                work_codes
                    .iter()
                    .any(|asked| asked.eq_ignore_ascii_case(code))
            };
            Ok(self
                .0
                .iter()
                .filter(|relation| {
                    asked(&relation.parent_work_code) || asked(&relation.child_work_code)
                })
                .cloned()
                .collect())
        }
    }

    fn work(code: &str) -> CatalogWork {
        CatalogWork {
            code: code.to_owned(),
            source_code: code.to_owned(),
            title: format!("Title {code}"),
            title_english: format!("English {code}"),
            added_date: String::new(),
            release_date: String::new(),
            updated_date: String::new(),
            age_rating: String::new(),
            release_type: String::new(),
            main_image_urls: Vec::new(),
            thumbnail_urls: vec![format!("https://images.invalid/{code}.jpg")],
            circles: Vec::new(),
            categories: Vec::new(),
            tags: Vec::new(),
            synthetic: false,
            latest_update: None,
        }
    }

    fn rom(sha: char) -> CatalogRom {
        CatalogRom {
            name: "pack.zip".to_owned(),
            size: "10".to_owned(),
            crc: String::new(),
            md5: String::new(),
            sha1: String::new(),
            sha256: sha.to_string().repeat(64),
            file_count: None,
            update_date: String::new(),
            version: String::new(),
        }
    }

    #[derive(Default)]
    struct Catalog {
        roms: BTreeMap<String, Vec<CatalogRom>>,
        files: Vec<&'static str>,
    }

    impl CatalogReader for Catalog {
        fn browse(&self, _: &CatalogQuery) -> Result<CatalogPage, CatalogError> {
            unimplemented!()
        }
        fn context(&self, _: &CatalogContextQuery) -> Result<CatalogContext, CatalogError> {
            unimplemented!()
        }
        fn read(&self, code: &str) -> Result<Option<CatalogWorkDetail>, CatalogError> {
            Ok(Some(CatalogWorkDetail {
                work: work(code),
                sample_image_urls: Vec::new(),
                file_formats: Vec::new(),
                supported_languages: Vec::new(),
                miscellanies: Vec::new(),
                voice_actors: Vec::new(),
                roms: self.roms.get(code).cloned().unwrap_or_default(),
                related_works: Vec::new(),
                rating: None,
                descriptions: Default::default(),
            }))
        }
        fn read_rom_contents(
            &self,
            _: &str,
            rom_position: usize,
        ) -> Result<Option<CatalogRomContents>, CatalogError> {
            assert_eq!(rom_position, 0);
            Ok(Some(CatalogRomContents {
                status: "ok".to_owned(),
                archive_format: "zip".to_owned(),
                entry_count: None,
                total_uncompressed_size: None,
                truncated: false,
                entries: self
                    .files
                    .iter()
                    .enumerate()
                    .map(|(index, path)| CatalogRomEntry {
                        entry_index: index as u64,
                        path: (*path).to_owned(),
                        extension: String::new(),
                        is_directory: path.ends_with('/'),
                        size: None,
                        crc32: String::new(),
                        md5: String::new(),
                        sha1: String::new(),
                        sha256: String::new(),
                        hash_status: String::new(),
                    })
                    .collect(),
            }))
        }
    }

    #[derive(Default)]
    struct Library {
        installations: Vec<Installation>,
        unpacked: Vec<PreparedPackageInstallation>,
        jobs: Vec<DeliveryJob>,
    }

    impl Library {
        /// A work from an archive, unpacked or not, reviewed and ready.
        fn with(mut self, id: &str, work: &str, unpacked: bool) -> Self {
            let (mut installation, mut prepared) = archive(&[]);
            installation.id = InstallationId(id.to_owned());
            installation
                .detection
                .catalog_identity
                .as_mut()
                .expect("fixture identity")
                .work_code = work.to_owned();
            prepared.installation_id = installation.id.clone();
            self.installations.push(installation);
            if unpacked {
                self.unpacked.push(prepared);
            }
            self
        }

        fn job(mut self, work: &str, status: DeliveryStatus) -> Self {
            self.jobs.push(DeliveryJob {
                id: DeliveryJobId(format!("job-{work}")),
                work_code: work.to_owned(),
                release_date: String::new(),
                version: String::new(),
                update_date: String::new(),
                archives: Vec::new(),
                install_folder: "/games".to_owned(),
                status,
                received_bytes: 0,
                problem: None,
                detail: None,
                installation_id: None,
                update: None,
                own_folder: false,
                reading: None,
                created_at: String::new(),
                updated_at: String::new(),
            });
            self
        }
    }

    impl InstallationStore for Library {
        fn create(&self, _: &Installation) -> Result<(), InstallationLibraryError> {
            unreachable!()
        }
        fn create_or_refresh(
            &self,
            _: &Installation,
        ) -> Result<Installation, InstallationLibraryError> {
            unreachable!()
        }
        fn read(
            &self,
            id: &InstallationId,
        ) -> Result<Option<Installation>, InstallationLibraryError> {
            Ok(self
                .installations
                .iter()
                .find(|installation| installation.id == *id)
                .cloned())
        }
        fn list(&self) -> Result<Vec<Installation>, InstallationLibraryError> {
            Ok(self.installations.clone())
        }
        fn replace_detection(
            &self,
            _: &InstallationId,
            _: &InstallationDetection,
            _: InstallationStatus,
            _: &str,
        ) -> Result<(), InstallationLibraryError> {
            unreachable!()
        }
        fn replace_overrides(
            &self,
            _: &InstallationId,
            _: &InstallationOverrides,
            _: InstallationStatus,
            _: &str,
        ) -> Result<(), InstallationLibraryError> {
            unreachable!()
        }
    }

    impl PackagePreparationStore for Library {
        fn read_prepared_package(
            &self,
            id: &InstallationId,
        ) -> Result<Option<PreparedPackageInstallation>, PackagePreparationError> {
            Ok(self
                .unpacked
                .iter()
                .find(|prepared| prepared.installation_id == *id)
                .cloned())
        }
        fn save_prepared_package(
            &self,
            _: &PreparedPackageInstallation,
        ) -> Result<(), PackagePreparationError> {
            unreachable!()
        }
    }

    impl DeliveryStore for Library {
        fn list_delivery_jobs(&self) -> Result<Vec<DeliveryJob>, DeliveryError> {
            Ok(self.jobs.clone())
        }
        fn save_delivery_job(&self, _: &DeliveryJob) -> Result<(), DeliveryError> {
            unreachable!()
        }
        fn remove_delivery_job(&self, _: &DeliveryJobId) -> Result<(), DeliveryError> {
            unreachable!()
        }
    }

    fn service(
        relations: Vec<CatalogRelation>,
        catalog: Catalog,
        library: Library,
    ) -> AddonService {
        let library = Arc::new(library);
        AddonService::new(
            Arc::new(Relations(relations)),
            Arc::new(catalog),
            library.clone(),
            library.clone(),
        )
        .with_jobs(library)
    }

    fn family() -> Vec<CatalogRelation> {
        vec![
            relation("RJ10000001", "RJ10000002", "dlc"),
            relation("RJ10000001", "RJ10000003", "patch"),
            relation("RJ10000001", "RJ10000004", "bonus"),
            relation("RJ10000001", "RJ10000005", "translation"),
            relation("RJ10000009", "RJ10000001", "side_ver"),
        ]
    }

    #[test]
    fn only_children_of_relations_that_need_the_base_are_add_ons() {
        let addons = service(family(), Catalog::default(), Library::default());
        assert_eq!(
            addons.base_of("RJ10000002").unwrap().as_deref(),
            Some("RJ10000001")
        );
        assert_eq!(
            addons.base_of("rj10000003").unwrap().as_deref(),
            Some("RJ10000001")
        );
        for alone in ["RJ10000001", "RJ10000004", "RJ10000005", "RJ10000008", " "] {
            assert_eq!(addons.base_of(alone).unwrap(), None, "{alone}");
        }
    }

    #[test]
    fn a_pair_related_in_two_ways_is_an_add_on_and_the_first_base_by_code_is_named() {
        let addons = service(
            vec![
                relation("RJ20000001", "RJ20000003", "translation"),
                relation("RJ20000001", "RJ20000003", "patch"),
                relation("RJ20000002", "RJ20000004", "dlc"),
                relation("RJ20000001", "RJ20000004", "ai_translation"),
            ],
            Catalog::default(),
            Library::default(),
        );
        assert_eq!(
            addons.base_of("RJ20000003").unwrap().as_deref(),
            Some("RJ20000001")
        );
        assert_eq!(
            addons.base_of("RJ20000004").unwrap().as_deref(),
            Some("RJ20000001")
        );
    }

    #[test]
    fn a_page_names_the_base_marks_installed_relatives_and_lists_installed_add_ons() {
        let addons = service(
            family(),
            Catalog::default(),
            Library::default()
                .with("entry-base", "RJ10000001", true)
                .with("entry-dlc", "RJ10000002", true)
                .with("entry-patch", "RJ10000003", false)
                .with("entry-bonus", "RJ10000004", true),
        );

        let base = addons.work("RJ10000001").unwrap();
        assert_eq!(base.base, None);
        assert_eq!(base.installed_related, ["RJ10000002", "RJ10000004"]);
        assert_eq!(
            base.installed_addons,
            [InstalledAddon {
                code: "RJ10000002".to_owned(),
                title: "Title RJ10000002".to_owned(),
                title_english: "English RJ10000002".to_owned(),
                thumbnail_urls: vec!["https://images.invalid/RJ10000002.jpg".to_owned()],
                installation_id: InstallationId("entry-dlc".to_owned()),
            }],
        );

        let dlc = addons.work("RJ10000002").unwrap();
        assert_eq!(
            dlc.base,
            Some(AddonWork {
                code: "RJ10000001".to_owned(),
                title: "Title RJ10000001".to_owned(),
                title_english: "English RJ10000001".to_owned(),
                relation_type: "dlc".to_owned(),
                thumbnail_urls: vec!["https://images.invalid/RJ10000001.jpg".to_owned()],
            }),
        );
        assert_eq!(
            addons
                .work("RJ10000003")
                .unwrap()
                .base
                .map(|base| base.relation_type),
            Some("patch".to_owned()),
        );
        assert_eq!(dlc.installed_related, ["RJ10000001", "RJ10000004"]);
        assert!(dlc.installed_addons.is_empty());

        assert_eq!(addons.work("RJ10000008").unwrap(), WorkAddons::default());
    }

    #[test]
    fn the_library_lists_its_add_ons_in_any_state() {
        let mut library = Library::default()
            .with("entry-base", "RJ10000001", true)
            .with("entry-dlc", "RJ10000002", true)
            .with("entry-patch", "RJ10000003", false)
            .with("entry-bonus", "RJ10000004", true);
        library.installations[2].status = InstallationStatus::NeedsReview;
        let addons = service(family(), Catalog::default(), library)
            .library()
            .unwrap();
        assert_eq!(
            addons
                .iter()
                .map(|addon| (addon.installation_id.0.as_str(), addon.base.code.as_str()))
                .collect::<Vec<_>>(),
            [("entry-dlc", "RJ10000001"), ("entry-patch", "RJ10000001")],
        );
        assert_eq!(addons[0].base.title, "Title RJ10000001");
    }

    struct UnderWay(&'static str);

    impl InstallsUnderWay for UnderWay {
        fn installing(&self, work_code: &str) -> bool {
            work_code.eq_ignore_ascii_case(self.0)
        }
    }

    fn nothing_here(_: &str) -> Option<WorkOnThisPc> {
        None
    }

    fn released() -> Catalog {
        Catalog {
            roms: BTreeMap::from([("RJ10000001".to_owned(), vec![rom('a')])]),
            files: Vec::new(),
        }
    }

    #[test]
    fn install_asks_about_a_base_that_is_not_installed_and_not_being_installed() {
        let ask = |library: Library| {
            service(family(), released(), library)
                .install_question("RJ10000002", &nothing_here)
                .unwrap()
        };

        let question = ask(Library::default()).expect("a question");
        assert_eq!(question.base.code, "RJ10000001");
        assert_eq!(question.base.title, "Title RJ10000001");
        assert_eq!(question.base_state, AddonBaseState::Missing);
        assert!(question.base_available);
        assert_eq!(question.base_source, BaseSource::Archive);
        assert_eq!(question.base_on_this_pc, None);

        // An entry whose archive is not unpacked is no installed base.
        let question =
            ask(Library::default().with("entry-base", "RJ10000001", false)).expect("a question");
        assert_eq!(question.base_state, AddonBaseState::NotInstalled);

        assert_eq!(
            ask(Library::default().with("entry-base", "RJ10000001", true)),
            None
        );
        for status in [
            DeliveryStatus::Queued,
            DeliveryStatus::Downloading,
            DeliveryStatus::Installing,
        ] {
            assert_eq!(
                ask(Library::default().job("RJ10000001", status)),
                None,
                "{status:?}"
            );
        }
        for status in [
            DeliveryStatus::Paused,
            DeliveryStatus::Failed,
            DeliveryStatus::Cancelled,
        ] {
            assert!(
                ask(Library::default().job("RJ10000001", status)).is_some(),
                "{status:?}"
            );
        }
        assert_eq!(
            service(
                family(),
                released(),
                Library::default().with("entry-base", "RJ10000001", false)
            )
            .with_installs_under_way(Arc::new(UnderWay("rj10000001")))
            .install_question("RJ10000002", &nothing_here)
            .unwrap(),
            None
        );
        assert_eq!(
            service(family(), released(), Library::default())
                .install_question("RJ10000004", &nothing_here)
                .unwrap(),
            None
        );
    }

    #[test]
    fn a_base_from_nowhere_is_said_and_a_stopped_download_counts_as_the_archive() {
        let question = service(family(), Catalog::default(), Library::default())
            .install_question("RJ10000003", &nothing_here)
            .unwrap()
            .expect("a question");
        assert!(!question.base_available);
        assert_eq!(question.base_source, BaseSource::Nowhere);

        let question = service(
            family(),
            Catalog::default(),
            Library::default().job("RJ10000001", DeliveryStatus::Paused),
        )
        .install_question("RJ10000003", &nothing_here)
        .unwrap()
        .expect("a question");
        assert_eq!(question.base_source, BaseSource::Archive);
    }

    fn copy(day: Option<&str>) -> FoundCopy {
        FoundCopy {
            session_id: dla_domain::scanner::ScanSessionId("session".to_owned()),
            key: "package:entry:base".to_owned(),
            kind: crate::scan_findings::ScanFindingKind::Archive,
            name: "base.zip".to_owned(),
            file_count: 1,
            size_bytes: 10,
            volume_count: 1,
            release: day.map(|day| GameVersion {
                day: day.to_owned(),
                version: None,
            }),
        }
    }

    fn newer() -> Option<GameVersion> {
        Some(GameVersion {
            day: "2026-02-01".to_owned(),
            version: Some("2.0".to_owned()),
        })
    }

    #[test]
    fn install_both_takes_the_base_from_this_pc_unless_the_archive_has_a_newer_one() {
        let newest = WorkOnThisPc {
            copy: Some(copy(Some("2026-02-01"))),
            ..WorkOnThisPc::default()
        };
        let unknown = WorkOnThisPc {
            copy: Some(copy(None)),
            ..WorkOnThisPc::default()
        };
        let older = WorkOnThisPc {
            copy: Some(copy(Some("2026-01-01"))),
            archive_newer: newer(),
            ..WorkOnThisPc::default()
        };
        let pending = |present: bool| WorkOnThisPc {
            pending: Some(PendingInstall {
                installation_id: InstallationId("entry-base".to_owned()),
                present,
            }),
            ..older.clone()
        };
        assert_eq!(base_source(Some(&newest), true), BaseSource::ThisPc);
        assert_eq!(base_source(Some(&unknown), true), BaseSource::ThisPc);
        assert_eq!(base_source(Some(&older), true), BaseSource::Archive);
        assert_eq!(base_source(Some(&older), false), BaseSource::ThisPc);
        assert_eq!(base_source(Some(&pending(true)), true), BaseSource::ThisPc);
        assert_eq!(
            base_source(Some(&pending(false)), true),
            BaseSource::Archive
        );
        assert_eq!(
            base_source(Some(&WorkOnThisPc::default()), true),
            BaseSource::Archive
        );
        assert_eq!(base_source(None, false), BaseSource::Nowhere);

        let question = service(family(), released(), Library::default())
            .install_question("RJ10000002", &|_| Some(unknown.clone()))
            .unwrap()
            .expect("a question");
        assert_eq!(question.base_source, BaseSource::ThisPc);
        assert_eq!(question.base_on_this_pc, Some(unknown));
    }

    #[test]
    fn an_add_on_goes_once_its_base_is_installed_and_waits_while_it_installs() {
        let turn = |library: Library, under_way: Option<&'static str>| {
            let mut addons = service(family(), Catalog::default(), library);
            if let Some(code) = under_way {
                addons = addons.with_installs_under_way(Arc::new(UnderWay(code)));
            }
            addons.read_install_turn("RJ10000002").unwrap()
        };
        assert_eq!(turn(Library::default(), None), InstallTurn::NeedsBase);
        assert_eq!(
            turn(
                Library::default().with("entry-base", "RJ10000001", false),
                None
            ),
            InstallTurn::NeedsBase
        );
        assert_eq!(
            turn(
                Library::default().with("entry-base", "RJ10000001", true),
                None
            ),
            InstallTurn::Go
        );
        assert_eq!(
            turn(
                Library::default().job("RJ10000001", DeliveryStatus::Downloading),
                None
            ),
            InstallTurn::Wait
        );
        assert_eq!(
            turn(
                Library::default().job("RJ10000001", DeliveryStatus::Paused),
                None
            ),
            InstallTurn::NeedsBase
        );
        assert_eq!(
            turn(
                Library::default().with("entry-base", "RJ10000001", false),
                Some("RJ10000001")
            ),
            InstallTurn::Wait
        );
        assert_eq!(
            service(family(), Catalog::default(), Library::default())
                .read_install_turn("RJ10000004")
                .unwrap(),
            InstallTurn::Go
        );
    }

    #[test]
    fn add_ons_that_need_each_other_are_refused_rather_than_wait_for_each_other() {
        let addons = service(
            vec![
                relation("RJ30000002", "RJ30000003", "dlc"),
                relation("RJ30000003", "RJ30000002", "dlc"),
                relation("RJ30000006", "RJ30000005", "dlc"),
                relation("RJ30000007", "RJ30000006", "dlc"),
            ],
            Catalog::default(),
            Library::default()
                .job("RJ30000002", DeliveryStatus::Queued)
                .job("RJ30000003", DeliveryStatus::Queued)
                .job("RJ30000006", DeliveryStatus::Queued)
                .with("entry-root", "RJ30000007", true),
        );
        assert_eq!(
            addons.read_install_turn("RJ30000002").unwrap(),
            InstallTurn::NeedsBase
        );
        assert_eq!(
            addons.read_install_turn("RJ30000003").unwrap(),
            InstallTurn::NeedsBase
        );
        // A chain whose first base is on its way waits for it.
        assert_eq!(
            addons.read_install_turn("RJ30000005").unwrap(),
            InstallTurn::Wait
        );
        assert_eq!(
            addons.read_install_turn("RJ30000006").unwrap(),
            InstallTurn::Go
        );
    }

    #[test]
    fn the_base_relation_says_what_the_add_on_is() {
        let addons = service(
            vec![
                relation("RJ20000001", "RJ20000003", "translation"),
                relation("RJ20000001", "RJ20000003", "AI_Translation"),
                relation("RJ20000001", "RJ20000003", "patch"),
                relation("RJ20000002", "RJ20000004", "dlc"),
                relation("RJ20000001", "RJ20000004", "live2d_patch"),
            ],
            Catalog::default(),
            Library::default().with("entry-dlc", "RJ20000004", true),
        );
        let named = |code: &str| {
            addons
                .work(code)
                .unwrap()
                .base
                .map(|base| (base.code, base.relation_type))
        };
        assert_eq!(
            named("RJ20000003"),
            Some(("RJ20000001".to_owned(), "patch".to_owned()))
        );
        assert_eq!(
            named("RJ20000004"),
            Some(("RJ20000001".to_owned(), "live2d_patch".to_owned()))
        );
        assert_eq!(
            addons.library().unwrap()[0].base.relation_type,
            "live2d_patch"
        );
    }

    #[test]
    fn needs_name_each_add_on_with_its_base_and_where_the_base_stands() {
        let needs = |library: Library| {
            service(family(), Catalog::default(), library)
                .needs(&[
                    "RJ10000002".to_owned(),
                    "rj10000003".to_owned(),
                    "RJ10000004".to_owned(),
                    "RJ10000001".to_owned(),
                    " ".to_owned(),
                ])
                .unwrap()
                .into_iter()
                .map(|need| {
                    (
                        need.work_code,
                        need.base.code,
                        need.base.title,
                        need.base.relation_type,
                        need.base_state,
                    )
                })
                .collect::<Vec<_>>()
        };
        let named = |held: AddonBaseState| {
            vec![
                (
                    "RJ10000002".to_owned(),
                    "RJ10000001".to_owned(),
                    "Title RJ10000001".to_owned(),
                    "dlc".to_owned(),
                    held,
                ),
                (
                    "rj10000003".to_owned(),
                    "RJ10000001".to_owned(),
                    "Title RJ10000001".to_owned(),
                    "patch".to_owned(),
                    held,
                ),
            ]
        };
        assert_eq!(needs(Library::default()), named(AddonBaseState::Missing));

        // An archive of the base that is not unpacked yet is not installed.
        let mut waiting = Library::default().with("entry-base", "RJ10000001", false);
        waiting.installations[0].status = InstallationStatus::NeedsReview;
        assert_eq!(needs(waiting), named(AddonBaseState::NotInstalled));
        let downloading = Library::default()
            .with("entry-base", "RJ10000001", false)
            .job("rj10000001", DeliveryStatus::Installing);
        assert_eq!(needs(downloading), named(AddonBaseState::Installing));
        let paused = Library::default().job("RJ10000001", DeliveryStatus::Paused);
        assert_eq!(needs(paused), named(AddonBaseState::Missing));

        // Unpacked, or a folder, it is installed in any state, also while
        // it waits for the player to choose what Play opens.
        let mut unpacked = Library::default().with("entry-base", "RJ10000001", true);
        unpacked.installations[0].status = InstallationStatus::NeedsReview;
        assert_eq!(needs(unpacked), named(AddonBaseState::Installed));
        let mut folder = Library::default().with("entry-base", "RJ10000001", false);
        folder.installations[0].status = InstallationStatus::NeedsReview;
        folder.installations[0].detection.package_inspection = None;
        assert_eq!(needs(folder), named(AddonBaseState::Installed));

        assert!(
            service(family(), Catalog::default(), Library::default())
                .needs(&["RJ10000004".to_owned(), "RJ10000008".to_owned()])
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn the_scanner_reads_the_bases_of_the_works_it_asks_about_only() {
        let addons = service(family(), Catalog::default(), Library::default());
        assert_eq!(
            addons
                .bases_of(&["RJ10000002".to_owned(), "RJ10000001".to_owned()])
                .unwrap(),
            HashMap::from([(
                "rj10000002".to_owned(),
                AddonBase {
                    code: "RJ10000001".to_owned(),
                    installed: false,
                    installing: false,
                }
            )]),
        );
        assert!(addons.bases_of(&[]).unwrap().is_empty());

        let installed = |library: Library| {
            service(family(), Catalog::default(), library)
                .bases_of(&["RJ10000003".to_owned()])
                .unwrap()["rj10000003"]
                .installed
        };
        assert!(!installed(Library::default().with(
            "entry-base",
            "RJ10000001",
            false
        )));
        assert!(installed(Library::default().with(
            "entry-base",
            "RJ10000001",
            true
        )));
    }

    #[test]
    fn a_base_that_is_an_add_on_itself_is_named_as_it_is() {
        let relations = vec![
            relation("RJ30000001", "RJ30000002", "patch"),
            relation("RJ30000002", "RJ30000003", "ai_translation"),
            relation("RJ30000003", "RJ30000002", "dlc"),
            relation("RJ30000004", "rj30000004", "dlc"),
        ];
        let addons = service(relations, Catalog::default(), Library::default());
        assert_eq!(addons.base_of("RJ30000004").unwrap(), None);
        assert_eq!(
            addons.base_of("RJ30000003").unwrap().as_deref(),
            Some("RJ30000002")
        );
        assert_eq!(
            addons
                .install_question("RJ30000003", &nothing_here)
                .unwrap()
                .map(|question| question.base.code),
            Some("RJ30000002".to_owned()),
        );
        assert_eq!(
            addons.base_of("RJ30000002").unwrap().as_deref(),
            Some("RJ30000001")
        );
    }

    #[test]
    fn the_readme_is_the_best_named_file_in_the_folder() {
        let mut library = Library::default().with("entry-dlc", "RJ10000002", true);
        library.installations[0]
            .detection
            .package_inspection
            .as_mut()
            .expect("fixture inspection")
            .catalog_release = Some(CatalogPackageRelease {
            rom_position: 0,
            rom_count: 1,
            name: "pack.zip".to_owned(),
            version: String::new(),
            update_date: String::new(),
        });
        let catalog = Catalog {
            roms: BTreeMap::new(),
            files: vec![
                "Pack/",
                "Pack/manual.txt",
                "Pack/readme_cn.txt",
                "Pack/Readme.txt",
                "Pack/data/save.dat",
            ],
        };
        let library = Arc::new(library);
        let readme = |present: &[&str]| {
            AddonService::new(
                Arc::new(Relations(family())),
                Arc::new(Catalog {
                    roms: catalog.roms.clone(),
                    files: catalog.files.clone(),
                }),
                library.clone(),
                library.clone(),
            )
            .with_start_files(Arc::new(Files::of(present)))
            .readme(&InstallationId("entry-dlc".to_owned()))
            .unwrap()
            .map(|(root, path)| (root, path.as_str().to_owned()))
        };
        assert_eq!(
            readme(&["Pack/manual.txt", "Pack/readme_cn.txt", "Pack/Readme.txt"]),
            Some(("/library/prepared".to_owned(), "Pack/Readme.txt".to_owned())),
        );
        assert_eq!(
            readme(&["Pack/manual.txt"]),
            Some(("/library/prepared".to_owned(), "Pack/manual.txt".to_owned())),
        );
        assert_eq!(readme(&["Pack/data/save.dat"]), None);
    }
}
