mod addon_games;
mod addon_renewals;
mod addons;
mod audio_panel;
mod catalog_import;
mod cheats;
#[cfg(feature = "chromium")]
mod chromium;
mod commands;
mod cover_protocol;
#[cfg(desktop)]
mod delivery;
#[cfg(desktop)]
mod delivery_access;
mod file_jobs;
mod fixes;
mod game_update;
mod install_queues;
mod launch;
#[cfg(desktop)]
mod launcher_update;
#[cfg(desktop)]
mod library_add;
mod license_texts;
mod made_subtitles;
mod media_protocol;
mod mini_player;
mod native_video;
mod operation;
mod package_preparation;
mod protocol_workers;
mod published;
mod read_only_navigation;
mod render_recovery;
mod saves;
mod scan_installs;
mod scanner;
mod search;
mod subtitle_packs;
mod support;
mod system_report;
mod translation;
#[cfg(desktop)]
mod work_sizes;

use std::sync::Arc;

#[cfg(desktop)]
use dla_application::work_sizes::WorkSizeService;
use dla_application::{
    addon_layers::{AddonLayerParts, AddonLayerService, LayerAsides},
    addons::{AddonPlaceTools, AddonService, AddonWorks, InstallsUnderWay},
    android_app::{AndroidAppAssociationStore, AndroidAppService},
    android_package::AndroidPackageService,
    catalog::{CatalogReader, CatalogService},
    catalog_artwork::CatalogArtworkCache,
    catalog_import::{
        CatalogGenerationKind, CatalogGenerationState, CatalogGenerationSummary,
        CatalogImportService, CatalogPackageProfile,
    },
    delivery::InstallFolderStore,
    fixes::{FixAsides, GameFixService},
    game_translation::{GameFolder, GameTranslationService, GameTranslationStore},
    identity::CatalogIdentityReader,
    installation::InstallationStore,
    installation_from_scan::{InstallationFromScanService, InstallationScanSource},
    installation_review::InstallationReviewService,
    launch::{
        LaunchActivityStore, LaunchClock, LaunchExecutor, LaunchOptionStore, LaunchService,
        ObservedLaunchActivityStore,
    },
    library_shelves::{LibraryActivityReader, LibraryShelvesService},
    made_subtitles::{MadeSubtitleStore, MadeSubtitlesService, VoiceTracks},
    maintenance::{
        InstalledFileNames, InstalledPathStore, LauncherFileChanges, LibraryMaintenanceFilesystem,
        LibraryMaintenanceService, LibraryMaintenanceStore,
    },
    media::{
        AudioWaveformReader, MediaInventoryReader, MediaService, MediaSessionStore,
        PersonalizedVoiceQueueService,
    },
    own_work::{OwnWorkArtworkStore, OwnWorkDetailsStore, OwnWorkService},
    package_inspection::PackageManifestReader,
    package_preparation::{
        PackageInstaller, PackagePreparationService, PackagePreparationStore, UnpackedFileStore,
    },
    personalization::{
        ContextualRecommendationProvider, LocalPersonalizationService, WorkPreferenceService,
        WorkPreferenceStore,
    },
    recommendation::{CatalogRecommendationReader, CatalogRecommendationService},
    scan_changes::ScanChangeService,
    scan_execution::ScanExecutionService,
    scan_findings::{AddonBases, IgnoredScanFindingStore, ScanFindingService},
    scanner::{
        ArchiveHasher, FilesystemScanner, ScanClock, ScanIdentifiers, ScanRepository,
        ScanRootLocationProvider, ScanRootPreferenceRepository, ScanRootPreferenceService,
    },
    search::{CatalogIndexSource, CatalogSearchIndex, CatalogSearchService},
    start_corrections::StartCorrectionShelf,
    start_program::StartFiles,
    translation::{TranslationService, TranslationStore},
};
use dla_archive::{
    DesktopAddonFiles, DesktopAddonFolders, DesktopFixFiles, DesktopInstalledFileNames,
    DesktopLibraryMaintenance, DesktopPackageInstaller, DesktopPackageManifestReader,
};
use dla_catalog_import::{
    CatalogImportAdapter, CatalogPackageAccessRegistry, VOICE_ACTORS_FIELD, all_fields,
    resolve_catalog_path,
};
use dla_cover_cache::DesktopCatalogArtworkCache;
use dla_game_translation::DesktopGameFolder;
use dla_launch::{
    DesktopFixMarks, DesktopLaunchExecutor, DesktopStartFiles, LocaleRemulator, Magpie,
    SystemLaunchClock,
};
use dla_media::{
    DesktopAudioDurations, DesktopAudioSubtitleReader, DesktopAudioWaveformReader,
    DesktopMediaInventory, DesktopTrackAudio, DesktopWorkFolder, MadeSubtitleFolder,
    OwnWorkArtworkFiles, THUMBNAIL_CACHE_LIMIT, ThumbnailCache,
};
#[cfg(desktop)]
use dla_scanner::DesktopWorkFolders;
use dla_scanner::{
    DesktopFilesystem, DesktopScanRootLocations, ScanAccessRegistry, SystemScanClock,
    SystemScanIdentifiers,
};
use dla_search_tantivy::TantivyCatalogSearch;
use dla_sqlite::{
    ReloadableCatalogStore, SqliteCatalogStore, SqliteLibraryStore, SqliteTranslationStore,
    StoredCatalogGeneration, current_timestamp, database_size,
};
use dla_translator::{SubtitlePackFolder, TranslatorSettingsFile};
use tauri::Manager;

use catalog_import::CatalogImportController;
use commands::AppState;
use package_preparation::{PackagePreparationController, PrepareNow};
use protocol_workers::ProtocolWorkers;
use scanner::{ScanController, TauriScanProgressSink};
use search::SearchIndexController;
use support::SupportRuntime;

// Finished scan and media sessions older than this are history the launcher
// no longer shows; the prune waits until the first screens have loaded,
// since it holds the library lock while it runs.
const HISTORY_RETENTION: time::Duration = time::Duration::days(30);
const HISTORY_PRUNE_DELAY: std::time::Duration = std::time::Duration::from_secs(20);

/// Installs a launcher update and ends the process when `pkexec` started
/// this program as root for that (ADR 0100); returns for every other start.
/// Called first in `main`, before CEF looks at the arguments.
#[cfg(all(feature = "chromium", target_os = "linux"))]
pub fn install_launcher_update_if_asked() {
    launcher_update::deb_install::install_as_root_if_asked();
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let arguments = std::env::args_os().collect::<Vec<_>>();
    let diagnostic_mode = arguments
        .iter()
        .any(|argument| argument == "--diagnostic-report");
    let context = tauri::generate_context!();
    #[cfg(feature = "chromium")]
    let profile = chromium::Profile::new(&context.config().identifier);
    #[cfg(all(feature = "chromium", target_os = "linux"))]
    if let Some(request) = dla_launcher_update::deb::parse_runner(&arguments) {
        let data = dirs::data_dir()
            .unwrap_or_default()
            .join(&context.config().identifier);
        launcher_update::deb_install::finish(request, &profile, &data);
    }
    #[cfg(all(feature = "chromium", target_os = "linux"))]
    let update_return = dla_launcher_update::deb::parse_return(&arguments);
    #[cfg(all(feature = "chromium", target_os = "linux"))]
    if !diagnostic_mode {
        profile.claim_or_hand_off(&arguments);
    }
    let builder = tauri::Builder::default();
    #[cfg(feature = "chromium")]
    let builder = builder.runtime(chromium::runtime(&profile));
    let builder = builder
        .plugin(dla_android_package_tauri::init())
        .manage(read_only_navigation::ReadOnlyNavigationState::from_cli_arguments(&arguments));
    #[cfg(desktop)]
    let builder = if diagnostic_mode {
        builder
    } else {
        let on_second_start = |app: &tauri::AppHandle, arguments: Vec<String>, _| {
            read_only_navigation::deliver_cli_arguments(app, &arguments);
            reveal_main_window(app);
        };
        #[cfg(not(feature = "chromium"))]
        let single_instance = tauri_plugin_single_instance::init(on_second_start);
        #[cfg(feature = "chromium")]
        let single_instance = tauri_plugin_single_instance::Builder::new()
            .callback(on_second_start)
            .dbus_id(profile.dbus_id())
            .build();
        builder.plugin(single_instance)
    };
    // Artwork and media get separate pools so a burst of cover downloads can
    // never delay the audio or video the user is already playing.
    let cover_workers =
        Arc::new(ProtocolWorkers::start("dla-cover", 8).expect("cover protocol worker threads"));
    let media_workers =
        Arc::new(ProtocolWorkers::start("dla-media", 4).expect("media protocol worker threads"));
    let media_protocol_workers = Arc::clone(&media_workers);
    let video_protocol_workers = Arc::clone(&media_workers);
    let builder = builder
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_deep_link::init())
        .register_asynchronous_uri_scheme_protocol(
            "dla-media",
            move |context, request, responder| {
                let app = context.app_handle().clone();
                media_protocol_workers.run(move || {
                    responder.respond(media_protocol::respond(&app, request));
                });
            },
        )
        .register_asynchronous_uri_scheme_protocol(
            "dla-video",
            move |context, request, responder| {
                let app = context.app_handle().clone();
                video_protocol_workers.run(move || {
                    responder.respond(media_protocol::respond_video_document(&app, request));
                });
            },
        )
        .register_asynchronous_uri_scheme_protocol(
            "dla-subtitle",
            move |context, request, responder| {
                let app = context.app_handle().clone();
                media_workers.run(move || {
                    responder.respond(media_protocol::respond_subtitle(&app, request));
                });
            },
        )
        .register_asynchronous_uri_scheme_protocol(
            "dla-cover",
            move |context, request, responder| {
                let app = context.app_handle().clone();
                cover_workers.run(move || {
                    responder.respond(cover_protocol::respond(&app, request));
                });
            },
        )
        .plugin(tauri_plugin_opener::init());
    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_dialog::init());
    let app = builder
        .setup(move |app| {
            let support = SupportRuntime::initialize(app, !diagnostic_mode)
                .map_err(std::io::Error::other)?;
            if let Err(error) = support::install_logging(app, &support) {
                eprintln!("DLA Launcher could not initialize file logging: {error}");
            }
            support::install_panic_capture(support.clone());
            app.manage(support.clone());
            #[cfg(target_os = "linux")]
            install_linux_termination_handlers(app.handle());
            #[cfg(all(feature = "chromium", target_os = "linux"))]
            chromium::remove_idle_glib_work_source();
            log::info!(
                target: "dla::lifecycle",
                "event=startup_begin run_id={} diagnostic_mode={diagnostic_mode}",
                support.run_id()
            );

            if diagnostic_mode {
                #[cfg(desktop)]
                {
                    if let Some(window) = app.get_webview_window("main") {
                        window.hide()?;
                    }
                    let handle = app.handle().clone();
                    tauri::async_runtime::spawn(async move {
                        let exit_code = match support::save_with_dialog(handle.clone(), support).await {
                            Ok(_) => 0,
                            Err(error) => {
                                eprintln!("DLA Launcher could not save the diagnostic report: {error}");
                                1
                            }
                        };
                        handle.exit(exit_code);
                    });
                    return Ok(());
                }
                #[cfg(mobile)]
                return Err(std::io::Error::other(
                    "diagnostic report mode is available only on desktop",
                )
                .into());
            }

            #[cfg(target_os = "linux")]
            {
                use tauri_plugin_deep_link::DeepLinkExt;

                if let Ok(data_directory) = app.path().data_dir() {
                    read_only_navigation::remove_legacy_link_handlers(
                        &data_directory.join("applications"),
                    );
                }
                if let Err(error) = app.deep_link().register_all() {
                    log::warn!(target: "dla::navigation", "event=deep_link_registration_failed error={error}");
                }
            }

            #[cfg(any(target_os = "android", target_os = "macos"))]
            read_only_navigation::install_open_url_listener(app);

            let product_result = (|| -> Result<(), Box<dyn std::error::Error>> {
            #[cfg(all(target_os = "linux", not(feature = "chromium")))]
            enable_media_protocol_cors(app)?;

            let data_directory = app.path().app_data_dir()?;
            let cache_directory = app.path().app_cache_dir()?;
            let cover_cache: Arc<dyn CatalogArtworkCache> = Arc::new(
                DesktopCatalogArtworkCache::open(
                    cache_directory.join("covers"),
                    data_directory.join("preferences/cover-cache.json"),
                )?,
            );
            let library = Arc::new(
                SqliteLibraryStore::open(&data_directory.join("library.sqlite"))?
                    .reporting_slow_locks(|slow| log::warn!(target: "dla::library", "{slow}")),
            );
            library.health_check()?;
            let fixture = dla_catalog::empty();
            let embedded_path = data_directory.join("catalog.sqlite");
            let embedded_store = Arc::new(SqliteCatalogStore::open(&embedded_path, &fixture)?);
            library.initialize_embedded_catalog(&StoredCatalogGeneration {
                summary: CatalogGenerationSummary {
                    id: "embedded".to_owned(),
                    snapshot_id: fixture.snapshot_id.clone(),
                    kind: CatalogGenerationKind::Embedded,
                    state: CatalogGenerationState::Available,
                    profile: CatalogPackageProfile::Custom,
                    source_name: "Empty catalog baseline".to_owned(),
                    package_name: String::new(),
                    imported_at: current_timestamp(),
                    work_count: fixture.works.len() as u64,
                    rom_count: fixture
                        .works
                        .iter()
                        .map(|work| work.roms.len() as u64)
                        .sum(),
                    database_bytes: database_size(&embedded_path),
                    fields: all_fields()
                        .into_iter()
                        .filter(|field| *field != VOICE_ACTORS_FIELD)
                        .map(str::to_owned)
                        .collect(),
                    failure_detail: String::new(),
                },
                catalog_path: "catalog.sqlite".to_owned(),
            })?;
            let active_generation = library.read_active_catalog_generation()?;
            let active_store = if active_generation.summary.id == "embedded" {
                embedded_store
            } else {
                let active_path =
                    resolve_catalog_path(&data_directory, &active_generation.catalog_path)?;
                match SqliteCatalogStore::open_existing(&active_path) {
                    Ok(store) => Arc::new(store),
                    Err(error) => {
                        library.mark_catalog_generation_failed(
                            &active_generation.summary.id,
                            &error.to_string(),
                        )?;
                        library.activate_catalog_generation("embedded")?;
                        Arc::new(SqliteCatalogStore::open(&embedded_path, &fixture)?)
                    }
                }
            };
            let catalog_store = Arc::new(ReloadableCatalogStore::new(active_store));
            let catalog_reader: Arc<dyn CatalogReader> = catalog_store.clone();
            let recommendation_reader: Arc<dyn CatalogRecommendationReader> = catalog_store.clone();
            let index_source: Arc<dyn CatalogIndexSource> = catalog_store.clone();
            let catalog_identity: Arc<dyn CatalogIdentityReader> = catalog_store.clone();
            let scanner_catalog_identity = Arc::clone(&catalog_identity);
            let tantivy_search = TantivyCatalogSearch::open(cache_directory.join("search/catalog"))?;
            let search_schema_changed = tantivy_search.built_for_another_schema();
            let search_index: Arc<dyn CatalogSearchIndex> = Arc::new(tantivy_search);
            let name_list = Arc::new(dla_translator::NameList::new());
            let search = Arc::new(
                CatalogSearchService::new(
                    index_source,
                    Arc::clone(&catalog_identity),
                    search_index,
                )
                .with_name_dictionary(name_list.clone()),
            );
            let search_index_controller = Arc::new(SearchIndexController::new(
                Arc::clone(&search),
                app.handle().clone(),
            ));
            // The Scanner's and Library's catalog lookups search too, so an
            // index of another schema is rebuilt now, not when Search opens.
            if search_schema_changed
                && let Err(error) = search_index_controller.start()
            {
                log::warn!(target: "dla::search", "event=search_rebuild_at_start_failed error={error}");
            }
            let catalog_package_access = Arc::new(CatalogPackageAccessRegistry::new());
            let catalog_import_adapter = Arc::new(CatalogImportAdapter::new(
                data_directory.clone(),
                Arc::clone(&catalog_package_access),
                Arc::clone(&catalog_store),
                Arc::clone(&library),
                Arc::clone(&search),
            )?);
            let catalog_import = Arc::new(CatalogImportController::new(
                Arc::new(CatalogImportService::new(catalog_import_adapter)),
                catalog_package_access,
                app.handle().clone(),
            ));
            let scan_repository: Arc<dyn ScanRepository> = library.clone();
            let scan_preference_repository: Arc<dyn ScanRootPreferenceRepository> = library.clone();
            let scan_root_locations: Arc<dyn ScanRootLocationProvider> =
                Arc::new(DesktopScanRootLocations::new());
            let scan_root_preferences = Arc::new(ScanRootPreferenceService::new(
                scan_preference_repository,
                scan_root_locations,
            ));
            let scan_access = Arc::new(ScanAccessRegistry::new());
            let desktop_filesystem = Arc::new(DesktopFilesystem::new(Arc::clone(&scan_access)));
            let filesystem_scanner: Arc<dyn FilesystemScanner> = desktop_filesystem.clone();
            let scan_changes = Arc::new(ScanChangeService::new(
                Arc::clone(&filesystem_scanner),
                library.clone(),
            ));
            #[cfg(desktop)]
            let known_digests = Arc::new(delivery::KnownDigests::default());
            #[cfg(desktop)]
            let archive_hasher: Arc<dyn ArchiveHasher> = Arc::new(delivery::KnownDigestHasher::new(
                desktop_filesystem,
                Arc::clone(&scan_access),
                Arc::clone(&known_digests),
            ));
            #[cfg(mobile)]
            let archive_hasher: Arc<dyn ArchiveHasher> = desktop_filesystem;
            let scan_clock: Arc<dyn ScanClock> = Arc::new(SystemScanClock);
            let scan_identifiers: Arc<dyn ScanIdentifiers> = Arc::new(SystemScanIdentifiers);
            let scan_progress = Arc::new(TauriScanProgressSink::new(app.handle().clone()));
            let scanner_service = Arc::new(ScanExecutionService::new(
                filesystem_scanner,
                archive_hasher,
                scanner_catalog_identity,
                scan_repository,
                scan_progress,
                scan_clock,
                scan_identifiers,
            ));
            scanner_service.interrupt_active_sessions()?;
            let scanner = Arc::new(ScanController::new(
                scanner_service,
                scan_changes,
                scan_access,
                scan_root_preferences,
            ));
            let installation_scan_source: Arc<dyn InstallationScanSource> = library.clone();
            let installation_store: Arc<dyn InstallationStore> = library.clone();
            let package_manifest_reader: Arc<dyn PackageManifestReader> =
                Arc::new(DesktopPackageManifestReader::new());
            let library_activity: Arc<dyn LibraryActivityReader> = library.clone();
            let library_shelves = Arc::new(LibraryShelvesService::new(
                Arc::clone(&installation_store),
                Arc::clone(&library_activity),
            ));
            let preference_store: Arc<dyn WorkPreferenceStore> = library.clone();
            let work_preferences =
                Arc::new(WorkPreferenceService::new(Arc::clone(&preference_store)));
            let recommendations =
                Arc::new(CatalogRecommendationService::new(recommendation_reader));
            let recommendation_provider: Arc<dyn ContextualRecommendationProvider> =
                recommendations.clone();
            let local_personalization = Arc::new(LocalPersonalizationService::new(
                Arc::clone(&preference_store),
                Arc::clone(&installation_store),
                Arc::clone(&library_activity),
                Arc::clone(&catalog_reader),
                recommendation_provider,
            ));
            let installation_from_scan =
                Arc::new(InstallationFromScanService::with_package_inspection(
                    Arc::clone(&installation_scan_source),
                    Arc::clone(&installation_store),
                    Arc::clone(&package_manifest_reader),
                    Arc::clone(&catalog_reader),
                ));
            let installation_review = Arc::new(InstallationReviewService::new(
                Arc::clone(&catalog_identity),
                Arc::clone(&installation_store),
            ));
            let package_preparation_store: Arc<dyn PackagePreparationStore> = library.clone();
            let unpacked_files: Arc<dyn UnpackedFileStore> = library.clone();
            let package_installer: Arc<dyn PackageInstaller> =
                Arc::new(DesktopPackageInstaller::new());
            let maintenance_store: Arc<dyn LibraryMaintenanceStore> = library.clone();
            let maintenance_filesystem: Arc<dyn LibraryMaintenanceFilesystem> =
                Arc::new(DesktopLibraryMaintenance::new());
            let launcher_file_changes: Arc<dyn LauncherFileChanges> = library.clone();
            let installed_file_names: Arc<dyn InstalledFileNames> =
                Arc::new(DesktopInstalledFileNames::new());
            let installed_paths: Arc<dyn InstalledPathStore> = library.clone();
            let fix_files = Arc::new(DesktopFixFiles::new());
            let addon_files = Arc::new(DesktopAddonFiles::new());
            // A loopback stand-in for trying a correction before it is
            // published.
            let published_starts = std::env::var("DLA_LAUNCHER_START_CORRECTIONS")
                .ok()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| dla_launch::PUBLISHED_START_CORRECTIONS.to_owned());
            let start_corrections = Arc::new(StartCorrectionShelf::new(
                dla_launch::BUILT_IN_START_CORRECTIONS,
                Arc::new(dla_launch::StartCorrectionFile::new(
                    cache_directory.join("start-programs/starts.json"),
                )),
                Arc::new(dla_launch::PublishedStartCorrections::at(
                    &published_starts,
                )),
            )?);
            #[cfg(desktop)]
            launch::watch_published_start_corrections(Arc::clone(&start_corrections));
            let start_files: Arc<dyn StartFiles> =
                Arc::new(DesktopStartFiles::new(start_corrections));
            let published_places = std::env::var("DLA_LAUNCHER_ADDON_PLACES")
                .ok()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| dla_game_translation::PUBLISHED_ADDON_PLACES.to_owned());
            let addon_places = Arc::new(dla_application::addon_places::AddonPlaceShelf::new(
                dla_game_translation::BUILT_IN_ADDON_PLACES,
                Arc::new(dla_game_translation::AddonPlaceFile::new(
                    cache_directory.join("addon-places/places.json"),
                )),
                Arc::new(dla_game_translation::PublishedAddonPlaces::at(
                    &published_places,
                )),
            )?);
            #[cfg(desktop)]
            published::watch_addon_places(Arc::clone(&addon_places));
            let install_queues = Arc::new(install_queues::InstallQueues::default());
            let addons = AddonService::new(
                catalog_store.clone(),
                Arc::clone(&catalog_reader),
                Arc::clone(&installation_store),
                Arc::clone(&package_preparation_store),
            )
            .with_start_files(Arc::clone(&start_files))
            .with_installs_under_way(Arc::clone(&install_queues) as Arc<dyn InstallsUnderWay>)
            .with_place_tools(AddonPlaceTools {
                folders: Arc::new(DesktopAddonFolders::new()),
                launcher_changes: Arc::clone(&launcher_file_changes),
                packed_games: Arc::new(DesktopGameFolder::new()),
            })
            .with_published_places(Arc::new(published::LoggedAddonPlaces::new(addon_places)));
            #[cfg(desktop)]
            let addons = addons.with_jobs(library.clone());
            let addons = Arc::new(addons);
            let maintenance = Arc::new(
                LibraryMaintenanceService::new(
                    Arc::clone(&installation_store),
                    Arc::clone(&package_preparation_store),
                    Arc::clone(&unpacked_files),
                    maintenance_store,
                    Arc::clone(&maintenance_filesystem),
                    Arc::clone(&package_manifest_reader),
                    Arc::clone(&package_installer),
                )
                .with_launcher_changes(launcher_file_changes)
                .with_file_names(installed_file_names, installed_paths)
                // A fix goes over an add-on's files, never the other way round.
                .with_fixes(Arc::new(LayerAsides::new(
                    library.clone(),
                    addon_files.clone(),
                )))
                .with_fixes(Arc::new(FixAsides::new(library.clone(), fix_files.clone())))
                .with_start_files(Arc::clone(&start_files))
                .with_addons(Arc::clone(&addons) as Arc<dyn AddonWorks>),
            );
            let locale_remulator =
                LocaleRemulator::new(data_directory.join("tools").join("locale-remulator"));
            let magpie = Magpie::new(data_directory.join("tools").join("magpie"));
            let launch_executor: Arc<dyn LaunchExecutor> = Arc::new(
                DesktopLaunchExecutor::new()
                    .with_locale_remulator(locale_remulator.clone())
                    .with_magpie(magpie.clone())
                    .with_runtime_downloads(data_directory.join("tools").join("rtp"))
                    .with_picture_effects(data_directory.join("tools").join("gamescope")),
            );
            let save_backup_store: Arc<dyn dla_application::save_backups::SaveBackupStore> =
                library.clone();
            let save_backups_under_way = launch::SaveBackupsUnderWay::default();
            let saves = Arc::new(dla_application::save_backups::SaveBackupService::new(
                Arc::clone(&installation_store),
                Arc::clone(&package_preparation_store),
                save_backup_store,
                Arc::new(dla_game_translation::DesktopSaveFiles::new(
                    data_directory.join("library/save-backups"),
                )),
            ));
            let launch_activity_store: Arc<dyn LaunchActivityStore> =
                Arc::new(ObservedLaunchActivityStore::new(
                    library.clone(),
                    Arc::new(launch::TauriLaunchActivityEvents::new(
                        app.handle().clone(),
                        Arc::clone(&saves),
                        save_backups_under_way.clone(),
                    )),
                ));
            let launch_clock: Arc<dyn LaunchClock> = Arc::new(SystemLaunchClock);
            let launch_options: Arc<dyn LaunchOptionStore> = library.clone();
            let launch = Arc::new(
                LaunchService::new(
                    Arc::clone(&installation_store),
                    Arc::clone(&package_preparation_store),
                    launch_executor,
                    launch_activity_store,
                    launch_clock,
                )
                .with_launch_options(Arc::clone(&launch_options))
                .with_fixes(library.clone())
                .with_start_files(Arc::clone(&start_files))
                .with_catalog(Arc::clone(&catalog_reader)),
            );
            launch.reconcile_after_restart()?;
            #[cfg(desktop)]
            let delivery_client = {
                use dla_delivery::{DeliveryClient, Endpoint};

                // A plain-HTTP loopback stand-in for the self-test, else the
                // private route when this build carries the launcher token.
                let self_test = std::env::var("DLA_LAUNCHER_DOWNLOADS")
                    .ok()
                    .filter(|value| !value.trim().is_empty());
                let (endpoint, forward) = match (self_test, delivery_access::embedded()) {
                    (Some(base), _) => (Some(Endpoint::self_test(&base)?), None),
                    (None, Some(access)) => {
                        let forward = Arc::new(delivery::Forward::new(
                            access,
                            delivery::cloudflared_sidecar(),
                        ));
                        let ca: Arc<[u8]> =
                            Arc::from(&include_bytes!("../../certs/dla-upload-ca.crt")[..]);
                        (
                            Some(Endpoint::private(ca).through(forward.dial())),
                            Some(forward),
                        )
                    }
                    (None, None) => (None, None),
                };
                // Every sign-in request opens the forward first; the
                // archive's other requests come after one.
                endpoint.map(DeliveryClient::new).transpose()?.map(|client| {
                    Arc::new(match forward {
                        Some(forward) => client.connecting_with(Arc::new(move || forward.ensure())),
                        None => client,
                    })
                })
            };
            #[cfg(desktop)]
            let overlay_source = {
                use dla_delivery::{Endpoint, OverlayClient};
                let ca = &include_bytes!(concat!(env!("OUT_DIR"), "/overlays-ca.crt"))[..];
                let self_test = std::env::var("DLA_LAUNCHER_OVERLAYS").ok()
                    .filter(|value| !value.trim().is_empty());
                let (endpoint, forward) = match (self_test, delivery_access::overlays()) {
                    (Some(base), _) => (Some(Endpoint::self_test(&base)?), None),
                    (None, Some(access)) if !ca.is_empty() => {
                        let forward = Arc::new(delivery::Forward::new(access, delivery::cloudflared_sidecar()));
                        (Some(Endpoint::overlays(Arc::from(ca)).through(forward.dial())), Some(forward))
                    }
                    _ => (None, None),
                };
                match (endpoint, delivery_client.as_ref()) {
                    (Some(endpoint), Some(session)) => Some((Arc::new(OverlayClient::new(endpoint, Arc::clone(session))?), forward)),
                    _ => None,
                }
            };
            let translation_store: Arc<dyn TranslationStore> = Arc::new(
                SqliteTranslationStore::open(&data_directory.join("translations.sqlite"))?,
            );
            let translation_service = Arc::new(
                TranslationService::new(translation_store)
                    .with_name_readings(name_list.clone()),
            );
            let game_translation_store: Arc<dyn GameTranslationStore> = library.clone();
            let game_folder: Arc<dyn GameFolder> = Arc::new(DesktopGameFolder::new());
            let mut game_translations = GameTranslationService::new(
                Arc::clone(&installation_store),
                Arc::clone(&package_preparation_store),
                game_translation_store,
                game_folder,
                Arc::clone(&translation_service),
            );
            let overlay_packs = translation::pack_source(
                #[cfg(desktop)]
                overlay_source,
            );
            if let Some(packs) = &overlay_packs {
                game_translations = game_translations.with_packs(packs.clone());
            }
            let game_translations = Arc::new(game_translations);
            let cheat_store: Arc<dyn dla_application::cheats::CheatStore> = library.clone();
            // A loopback stand-in for trying a sheet before it is published.
            let published_sheets = std::env::var("DLA_LAUNCHER_CHEAT_SHEETS")
                .ok()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| dla_game_translation::PUBLISHED_CHEAT_SHEETS.to_owned());
            let cheat_sheets = Arc::new(dla_application::cheat_sheets::CheatSheetShelf::new(
                dla_game_translation::BUILT_IN_CHEAT_SHEETS,
                Arc::new(dla_game_translation::CheatSheetFile::new(
                    cache_directory.join("cheats/sheets.json"),
                )),
                Arc::new(dla_game_translation::PublishedCheatSheets::at(
                    &published_sheets,
                )),
            )?);
            let cheats = Arc::new(dla_application::cheats::CheatService::new(
                Arc::clone(&installation_store),
                Arc::clone(&package_preparation_store),
                cheat_store,
                Arc::new(dla_game_translation::DesktopCheatFolder::new()),
                cheat_sheets.clone(),
                saves.clone(),
            ));
            #[cfg(desktop)]
            cheats::watch_published_sheets(Arc::clone(&cheat_sheets));
            let translation_and_cheats = Arc::new(
                dla_application::translation_and_cheats::TranslationAndCheats::new(
                    Arc::clone(&game_translations),
                    Arc::clone(&cheats),
                ),
            );
            let fix_launcher_changes: Arc<dyn LauncherFileChanges> = library.clone();
            let mut fixes = GameFixService::new(
                Arc::clone(&installation_store),
                Arc::clone(&package_preparation_store),
                library.clone(),
                fix_files,
                Arc::new(DesktopFixMarks::new()),
            )
            .with_catalog(Arc::clone(&catalog_reader))
            .with_start_files(Arc::clone(&start_files))
            .with_launcher_changes(fix_launcher_changes)
            .with_addons(library.clone())
            .with_changes_around(Arc::clone(&translation_and_cheats)
                as Arc<dyn dla_application::fixes::LauncherChangesAroundFix>);
            let subtitle_packs = overlay_packs.as_ref().map(|packs| {
                Arc::new(
                    dla_application::subtitle_packs::SubtitlePacks::new(
                        Arc::new(subtitle_packs::LoggedPublishedSubtitles(packs.clone())),
                        Arc::new(subtitle_packs::LoggedSubtitleCache(Arc::new(
                            SubtitlePackFolder::new(cache_directory.join("subtitles/packs")),
                        ))),
                        Arc::new(DesktopAudioDurations),
                    )
                    .with_catalog(Arc::clone(&catalog_reader)),
                )
            });
            if let Some(packs) = overlay_packs {
                fixes = fixes.with_published(Arc::new(fixes::LoggedPublishedFixes::new(packs)));
            }
            // Before any start, and before translations are prepared: a fix
            // cut short is finished from its record while nothing else
            // touches the game folder.
            match fixes.recover() {
                Ok(recovery) => {
                    log::info!(
                        target: "dla::fixes",
                        "event=game_fix_recovery rolled_back={} completed={} orphan_asides={}",
                        recovery.rolled_back,
                        recovery.completed,
                        recovery.orphan_asides
                    );
                    for (installation_id, error) in recovery.unfinished {
                        log::warn!(
                            target: "dla::fixes",
                            "event=game_fix_recovery_unfinished installation_id={} error={error}",
                            installation_id.0
                        );
                    }
                }
                Err(error) => log::warn!(
                    target: "dla::fixes",
                    "event=game_fix_recovery_failed error={error}"
                ),
            }
            let fix_service = Arc::new(fixes);
            let file_jobs = Arc::new(file_jobs::FileJobs::default());
            let fixes = Arc::new(fixes::GameFixController::new(
                Arc::clone(&fix_service),
                Arc::clone(&file_jobs),
                app.handle().clone(),
            ));
            let addon_layers = Arc::new(
                AddonLayerService::new(AddonLayerParts {
                    addons: Arc::clone(&addons),
                    installations: Arc::clone(&installation_store),
                    preparations: Arc::clone(&package_preparation_store),
                    store: library.clone(),
                    fixes: library.clone(),
                    files: addon_files,
                    marks: Arc::new(DesktopFixMarks::new()),
                    catalog: Arc::clone(&catalog_reader),
                })
                .with_changes_around(Arc::clone(&translation_and_cheats)
                    as Arc<dyn dla_application::fixes::LauncherChangesAroundFix>)
                .with_saves(saves.clone()),
            );
            addon_games::recover(&addon_layers);
            let addon_games = Arc::new(addon_games::AddonGameController::new(
                Arc::clone(&addon_layers),
                Arc::clone(&file_jobs),
                Arc::clone(&launch),
                app.handle().clone(),
            ));
            let renewed = Arc::downgrade(&addon_games);
            file_jobs.when_free(move |id| {
                if let Some(addon_games) = renewed.upgrade() {
                    addon_games.renew_later(Some(id));
                }
            });
            addon_games.renew_later(None);
            let media_sessions: Arc<dyn MediaSessionStore> = library.clone();
            let media_inventory: Arc<dyn MediaInventoryReader> =
                Arc::new(DesktopMediaInventory::new());
            let own_work_details: Arc<dyn OwnWorkDetailsStore> = library.clone();
            let own_work_artwork: Arc<dyn OwnWorkArtworkStore> = Arc::new(
                OwnWorkArtworkFiles::new(data_directory.join("library/artwork")),
            );
            let own_works = Arc::new(OwnWorkService::new(
                Arc::clone(&installation_store),
                Arc::clone(&package_preparation_store),
                Arc::clone(&media_inventory),
                own_work_details,
                own_work_artwork,
            ));
            let orphans = Arc::clone(&own_works);
            if let Err(error) = std::thread::Builder::new()
                .name("dla-own-work-artwork-prune".to_owned())
                .spawn(move || {
                    if let Err(error) = orphans.remove_orphaned_artwork() {
                        log::warn!("own work artwork cleanup failed: {error}");
                    }
                })
            {
                log::warn!("own work artwork cleanup could not start: {error}");
            }
            // Made with the player's own servers and kept as the player's
            // data, apart from the library and the rebuildable caches.
            let made_subtitle_store: Arc<dyn MadeSubtitleStore> = Arc::new(
                MadeSubtitleFolder::new(data_directory.join("subtitles/made")),
            );
            let audio_waveforms: Arc<dyn AudioWaveformReader> = Arc::new(
                DesktopAudioWaveformReader::new(cache_directory.join("media/waveforms")),
            );
            let mut media = MediaService::new(
                Arc::clone(&installation_store),
                Arc::clone(&package_preparation_store),
                Arc::clone(&media_sessions),
                media_inventory,
                audio_waveforms,
            )
            .with_fixes(library.clone())
            .with_subtitles(Arc::new(DesktopAudioSubtitleReader))
            .with_work_folders(Arc::new(DesktopWorkFolder))
            .with_durations(Arc::new(DesktopAudioDurations))
            .with_romanizer(name_list.clone())
            .with_subtitle_corrections(library.clone())
            .with_made_subtitles(Arc::clone(&made_subtitle_store));
            if let Some(packs) = subtitle_packs {
                media = media.with_subtitle_packs(packs);
            }
            let media = Arc::new(media);
            media.reconcile_after_restart(&current_timestamp())?;
            let made_subtitles = Arc::new(
                MadeSubtitlesService::new(
                    Arc::clone(&media) as Arc<dyn VoiceTracks>,
                    Arc::clone(&translation_service),
                    made_subtitle_store,
                    Arc::new(DesktopTrackAudio),
                )
                .with_word_starts(name_list)
                .with_word_lists(library.clone()),
            );
            let translation = Arc::new(translation::TranslationController::new(
                translation_service,
                Arc::clone(&game_translations),
                Arc::clone(&made_subtitles),
                TranslatorSettingsFile::new(data_directory.join("preferences/translation.json")),
                Arc::clone(&launch),
                app.handle().clone(),
            ));
            made_subtitles::start_worker(Arc::clone(&made_subtitles), app.handle().clone());
            let personalized_voice = Arc::new(PersonalizedVoiceQueueService::new(
                Arc::clone(&media),
                Arc::clone(&installation_store),
                media_sessions,
                preference_store,
                library_activity,
            ));
            let package_preparation = Arc::new(PackagePreparationController::new(
                Arc::new(PackagePreparationService::new(
                    Arc::clone(&installation_store),
                    Arc::clone(&package_preparation_store),
                    unpacked_files,
                    package_manifest_reader,
                    package_installer,
                )),
                app.handle().clone(),
            ));
            let old_version_store: Arc<dyn dla_application::game_update::OldVersionStore> =
                library.clone();
            let old_versions = Arc::new(dla_application::game_update::OldVersions::new(
                old_version_store,
                Arc::clone(&maintenance_filesystem),
            ));
            let game_updates = Arc::new(game_update::GameUpdates {
                carry: Arc::new(dla_application::game_update::GameUpdateCarryOver::new(
                    Arc::clone(&saves),
                    translation_and_cheats,
                )),
                old_versions: Arc::clone(&old_versions),
                prepared: Arc::clone(&package_preparation_store),
                records: Arc::clone(&installation_store),
                maintenance: Arc::clone(&maintenance),
                fixes: fix_service,
                addons: Arc::clone(&addon_games),
                jobs: Arc::clone(&file_jobs),
            });
            // Without a route the service still lists and removes jobs;
            // nothing can sign in, so nothing is downloaded.
            #[cfg(desktop)]
            let (delivery_remote, delivery_reachable) = match &delivery_client {
                Some(client) => (Arc::clone(client), true),
                None => (
                    Arc::new(dla_delivery::DeliveryClient::new(
                        dla_delivery::Endpoint::self_test("http://127.0.0.1:9/v1")?,
                    )?),
                    false,
                ),
            };
            #[cfg(desktop)]
            let account_line = Arc::new(delivery::AccountLine::default());
            #[cfg(desktop)]
            let delivery = {
                use dla_application::delivery::{DeliveryService, DeliveryStore};
                use dla_delivery::{FileTransfer, ManifestLocator};

                let client = delivery_client;
                let remote = Arc::clone(&delivery_remote);
                let delivery_store: Arc<dyn DeliveryStore> = library.clone();
                let install_folders: Arc<dyn InstallFolderStore> = library.clone();
                let service = Arc::new(DeliveryService::new(
                    Arc::clone(&catalog_reader),
                    delivery_store,
                    install_folders,
                    Arc::new(ManifestLocator::new(
                        Arc::clone(&remote),
                        Some(data_directory.join("delivery/manifests.json")),
                    )),
                    Arc::new(FileTransfer::new(remote)),
                    Arc::new(
                        delivery::ShellInstaller::new(
                            Arc::clone(&scanner),
                            Arc::clone(&installation_from_scan),
                            Arc::clone(&installation_store),
                            Arc::clone(&package_preparation_store),
                            Arc::clone(&package_preparation) as Arc<dyn PrepareNow>,
                            Arc::clone(&installation_review),
                            known_digests,
                        )
                        .with_updates(Arc::clone(&game_updates))
                        .with_addons(Arc::clone(&addons) as Arc<dyn AddonWorks>),
                    ),
                    Arc::new(
                        dla_application::delivery::LibraryStagedFiles::new(
                            Arc::clone(&installation_store),
                            Arc::clone(&package_preparation_store),
                        )
                        .with_removal(Arc::clone(&maintenance)),
                    ),
                )
                .with_addons(Arc::clone(&addons) as Arc<dyn AddonBases>));
                service.reconcile_after_restart(&current_timestamp())?;
                // The entry is named after this build's own identifier, which
                // differs between builds, so no build reads another's.
                let config = app.config();
                let remembered = Arc::new(
                    dla_application::remembered_sign_in::RememberedSignInService::new(
                        Arc::new(dla_keyring::SystemPasswordStore::new(
                            &config.identifier,
                            config.product_name.as_deref().unwrap_or(&config.identifier),
                            data_directory.join("delivery/forget-sign-in"),
                        )),
                        Arc::clone(&delivery_remote) as Arc<dyn dla_application::remembered_sign_in::SignInArchive>,
                    ),
                );
                Arc::new(
                    delivery::DeliveryController::new(
                        service,
                        client,
                        app.handle().clone(),
                    )
                    .with_installations(
                        Arc::clone(&installation_store),
                        Arc::clone(&package_preparation_store),
                    )
                    .with_line(Arc::clone(&account_line))
                    .with_remembered(remembered)
                    .with_queues(Arc::clone(&install_queues)),
                )
            };
            #[cfg(desktop)]
            install_queues.set_delivery(&delivery);
            let ignored_findings: Arc<dyn IgnoredScanFindingStore> = library.clone();
            let scan_findings = Arc::new(
                ScanFindingService::new(
                    installation_scan_source,
                    ignored_findings,
                    Arc::clone(&installation_store),
                    installation_from_scan,
                    Arc::clone(&installation_review),
                )
                .with_versions(
                    Arc::clone(&catalog_reader),
                    Arc::clone(&package_preparation_store),
                )
                .with_addons(Arc::clone(&addons) as Arc<dyn AddonBases>),
            );
            let install_folders: Arc<dyn InstallFolderStore> = library.clone();
            let scan_installs = Arc::new(
                scan_installs::ScanInstallController::new(
                    Arc::clone(&scan_findings),
                    Arc::clone(&package_preparation),
                    Arc::clone(&installation_review),
                    Arc::clone(&maintenance),
                    Arc::clone(&install_folders),
                    app.handle().clone(),
                )
                .with_updates(game_updates)
                .with_queues(Arc::clone(&install_queues)),
            );
            install_queues.set_scanner(&scan_installs);
            #[cfg(desktop)]
            let library_add = Arc::new(library_add::LibraryAddController::new(
                Arc::clone(&scanner),
                Arc::clone(&scan_findings),
                Arc::clone(&scan_installs),
                Arc::clone(&installation_store),
                install_folders,
                app.handle().clone(),
            ));
            #[cfg(desktop)]
            let install_blockers = Arc::new(launcher_update::InstallBlockers {
                launch: Arc::clone(&launch),
                delivery: Arc::clone(&delivery),
                file_jobs: Arc::clone(&file_jobs),
                preparation: Arc::clone(&package_preparation),
                scan_installs: Arc::clone(&scan_installs),
                library_add: Arc::clone(&library_add),
            });
            #[cfg(desktop)]
            let work_sizes = {
                let sizes = Arc::new(work_sizes::WorkSizeController::new(
                    WorkSizeService::new(
                        Arc::clone(&installation_store),
                        Arc::clone(&package_preparation_store),
                        library.clone(),
                        Arc::new(DesktopWorkFolders),
                    ),
                    install_blockers.clone(),
                    {
                        use tauri::Emitter;

                        let app = app.handle().clone();
                        move |size| {
                            if let Err(error) = app.emit(work_sizes::WORK_SIZE_MEASURED_EVENT, size) {
                                log::warn!(target: "dla::sizes", "event=work_size_not_told error={error}");
                            }
                        }
                    },
                ));
                let changing = Arc::clone(&sizes);
                file_jobs.when_changing(move |id| changing.changing(id));
                sizes.start();
                sizes
            };
            #[cfg(desktop)]
            let launcher_update = {
                use dla_application::launcher_update::{LauncherUpdatePorts, LauncherUpdateService};
                use dla_launcher_update::{InstallerVerifier, UpdateFiles};

                let verifier = Arc::new(InstallerVerifier::new(launcher_update::embedded_key()));
                let sources = launcher_update::sources(
                    delivery_remote,
                    delivery_reachable,
                    verifier.clone(),
                );
                let package = sources.package.filter(|_| verifier.has_key());
                let service = Arc::new(LauncherUpdateService::new(
                    env!("DLA_LAUNCHER_VERSION").to_owned(),
                    package,
                    LauncherUpdatePorts {
                        feed: Arc::clone(&sources.feed),
                        transfer: sources.transfer,
                        verifier,
                        installer: sources.installer,
                        player_installer: sources.player_installer,
                        blockers: install_blockers,
                        store: Arc::new(
                            UpdateFiles::new(&data_directory)
                                .with_hand_out(launcher_update::hand_out_folder(app.handle())),
                        ),
                        events: Arc::new(launcher_update::TauriUpdateEvents(app.handle().clone())),
                    },
                ));
                #[cfg(all(feature = "chromium", target_os = "linux"))]
                if let Some(why) = update_return {
                    log::warn!(
                        target: "dla::update",
                        "event=install_not_finished return={why:?} log={:?}",
                        launcher_update::deb_install::read_log(&data_directory)
                    );
                    service.came_back(why);
                }
                let updater = Arc::new(launcher_update::LauncherUpdater::new(
                    service,
                    sources.feed,
                    account_line,
                ));
                updater.start();
                updater
            };
            #[cfg(desktop)]
            {
                let updates = Arc::clone(&launcher_update);
                delivery.stay_signed_in(move || updates.wake());
            }
            let android_package = Arc::new(AndroidPackageService::new(Arc::clone(
                &app.state::<dla_android_package_tauri::AndroidPackagePlatformState>().0,
            )));
            let android_app_store: Arc<dyn AndroidAppAssociationStore> = library.clone();
            let android_app = Arc::new(AndroidAppService::new(
                android_app_store,
                catalog_identity,
                Arc::clone(
                    &app.state::<dla_android_package_tauri::AndroidAppPlatformState>().0,
                ),
            ));

            let history = Arc::clone(&library);
            if let Err(error) = std::thread::Builder::new()
                .name("dla-history-prune".to_owned())
                .spawn(move || {
                    std::thread::sleep(HISTORY_PRUNE_DELAY);
                    let cutoff = (time::OffsetDateTime::now_utc() - HISTORY_RETENTION)
                        .format(&time::format_description::well_known::Rfc3339);
                    let pruned = cutoff
                        .map_err(|error| error.to_string())
                        .and_then(|cutoff| {
                            history
                                .prune_history(&cutoff)
                                .map_err(|error| error.to_string())
                        });
                    match pruned {
                        Ok(report) => log::info!(
                            target: "dla::lifecycle",
                            "event=history_pruned scan_sessions={} media_sessions={}",
                            report.scan_sessions,
                            report.media_sessions
                        ),
                        Err(error) => log::warn!("library history prune failed: {error}"),
                    }
                })
            {
                log::warn!("library history prune could not start: {error}");
            }
            let thumbnails = ThumbnailCache::new(cache_directory.join("media/thumbnails"));
            let pruned = thumbnails.clone();
            if let Err(error) = std::thread::Builder::new()
                .name("dla-thumbnail-prune".to_owned())
                .spawn(move || {
                    if let Err(error) = pruned.prune(THUMBNAIL_CACHE_LIMIT) {
                        log::warn!("media thumbnail cache prune failed: {error}");
                    }
                })
            {
                log::warn!("media thumbnail cache prune could not start: {error}");
            }
            app.manage(thumbnails);
            app.manage(addons::AddonState(addons));
            app.manage(audio_panel::AudioPanel::new(
                data_directory.join("preferences/audio-panel.json"),
            ));
            #[cfg(desktop)]
            app.manage(mini_player::MiniPlayer::new(
                mini_player::find_program(),
                data_directory.join("preferences/mini-player.json"),
                cache_directory.join("mini-player"),
                mini_player::page_sink(app.handle()),
            ));
            app.manage(AppState {
                android_app,
                android_package,
                catalog: Arc::new(CatalogService::new(catalog_reader)),
                cover_cache,
                recommendations,
                search,
                search_index_controller,
                scanner,
                catalog_import,
                scan_findings,
                scan_installs,
                #[cfg(desktop)]
                library_add,
                installation_review,
                library_shelves,
                work_preferences,
                own_works,
                local_personalization,
                package_preparation,
                maintenance,
                launch,
                launch_options,
                locale_remulator,
                magpie,
                translation,
                made_subtitles,
                cheats,
                cheat_sheets,
                fixes,
                addon_games,
                file_jobs,
                saves,
                save_backups_under_way,
                close_question: launch::CloseQuestion::default(),
                old_versions,
                media,
                personalized_voice,
                native_video: Arc::new(native_video::NativeVideoController::default()),
                #[cfg(desktop)]
                delivery,
                #[cfg(desktop)]
                launcher_update,
                #[cfg(desktop)]
                work_sizes,
            });
            Ok(())
            })();
            match product_result {
                Ok(()) => {
                    if let Err(error) = support.mark_startup_ready() {
                        log::warn!(target: "dla::support", "event=run_marker_update_failed error={error}");
                    }
                    Ok(())
                }
                Err(error) => {
                    support.record_startup_failure(&error.to_string());
                    Err(error)
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::browse_catalog,
            commands::read_catalog_context,
            commands::read_catalog_facets,
            commands::read_catalog_work,
            commands::read_catalog_works,
            commands::read_catalog_recommendations,
            commands::read_catalog_rom_contents,
            commands::read_android_package_state,
            commands::list_android_apps,
            commands::associate_installed_android_app,
            commands::launch_android_app,
            commands::remove_android_app_association,
            commands::select_and_inspect_android_package,
            commands::clear_android_package_selection,
            commands::open_android_package_source_approval,
            commands::request_android_package_install,
            commands::read_cover_cache_summary,
            commands::configure_cover_cache,
            commands::read_system_report,
            license_texts::read_license_texts,
            commands::read_search_index_status,
            commands::rebuild_search_index,
            commands::cancel_search_index_rebuild,
            commands::read_search_index_rebuild_progress,
            commands::cleanup_search_index_cache,
            commands::search_catalog,
            commands::search_catalog_suggestions,
            commands::read_scan_root_preference,
            commands::select_scan_root,
            commands::select_preferred_scan_root,
            commands::reset_scan_root_preference,
            commands::prepare_preferred_scan_root,
            commands::start_library_scan,
            commands::start_automatic_library_scan,
            commands::cancel_library_scan,
            commands::read_latest_library_scan,
            commands::browse_library_scan_issues,
            commands::list_scan_findings,
            commands::set_scan_finding_ignored,
            commands::add_scan_findings,
            commands::update_from_scan_finding,
            commands::find_update_on_this_pc,
            commands::find_work_on_this_pc,
            commands::read_scan_installs,
            commands::install_library_archive,
            commands::cancel_scan_install,
            commands::select_install_folder,
            commands::start_library_add,
            commands::read_library_add,
            commands::confirm_library_add,
            commands::cancel_library_add,
            commands::dismiss_library_add,
            commands::read_library_shelves,
            commands::read_work_sizes,
            commands::read_work_preference,
            commands::list_work_preferences,
            commands::replace_work_preference,
            commands::read_local_personalization,
            commands::list_library_installations_for_work,
            commands::read_library_installation,
            commands::save_library_installation_review,
            commands::list_own_work_details,
            commands::read_own_work_details,
            commands::save_own_work_details,
            commands::list_installation_images,
            commands::import_own_work_artwork,
            commands::import_own_work_artwork_file,
            commands::select_installation_location,
            commands::read_delivery,
            commands::delivery_sign_in,
            commands::delivery_sign_out,
            commands::delivery_sign_out_everywhere,
            commands::dismiss_delivery_signed_out,
            commands::delivery_install,
            commands::delivery_update,
            commands::delivery_pause,
            commands::delivery_resume,
            commands::delivery_cancel,
            commands::delivery_remove,
            commands::select_delivery_install_folder,
            commands::read_delivery_install_folder_space,
            commands::read_launcher_update,
            commands::set_launcher_update_automatic,
            commands::check_launcher_update,
            commands::download_launcher_update,
            commands::later_launcher_update,
            commands::install_launcher_update,
            commands::read_prepared_package,
            commands::read_prepared_packages,
            commands::read_installation_health,
            commands::read_installation_healths,
            commands::verify_library_installation,
            commands::locate_library_installation,
            commands::rescan_library_installation,
            commands::repair_library_installation,
            commands::remove_library_installation,
            commands::uninstall_library_installation,
            commands::open_installation_folder,
            addons::read_work_addons,
            addons::read_library_addons,
            addons::read_addon_needs,
            addons::read_addon_install_question,
            addons::has_installation_readme,
            addons::open_installation_readme,
            addon_games::read_addon_game,
            addon_games::read_game_addons,
            addon_games::read_library_addon_games,
            addon_games::forget_addons_back,
            addon_games::install_addon_into_game,
            addon_games::remove_addon_from_game,
            addons::open_addon_place,
            commands::read_launch_options,
            commands::save_launch_options,
            commands::cleanup_library_maintenance,
            commands::check_library_file_names,
            commands::fix_library_file_names,
            commands::fix_all_library_file_names,
            commands::read_package_preparation_progress,
            commands::list_old_versions,
            commands::delete_old_version,
            commands::read_missing_runtime,
            commands::install_missing_runtime,
            commands::read_windows_only,
            commands::read_windows_only_works,
            fixes::read_game_fix,
            fixes::apply_game_fix,
            fixes::undo_game_fix,
            commands::launch_library_installation,
            commands::try_next_library_program,
            commands::read_quick_exit_offer,
            commands::undo_remembered_start,
            commands::read_start_programs,
            commands::stop_library_launch,
            commands::close_launcher_and_games,
            commands::acknowledge_close_request,
            commands::list_recent_launches,
            commands::list_installation_launch_history,
            commands::reset_library_play_time,
            translation::read_translation_settings,
            translation::save_translation_settings,
            translation::test_translator,
            translation::save_speech_server,
            translation::test_speech_server,
            cheats::read_game_cheats,
            cheats::check_cheat_sheets,
            cheats::turn_on_game_cheats,
            cheats::turn_off_game_cheats,
            cheats::set_game_cheat,
            saves::read_game_saves,
            saves::back_up_game_saves,
            saves::restore_game_saves,
            saves::delete_game_save_backup,
            saves::keep_game_save_backup,
            saves::set_game_saves_after_playing,
            translation::read_game_translation,
            translation::list_shown_game_translations,
            translation::turn_on_game_translation,
            translation::show_game_translation,
            translation::remove_game_translation,
            translation::prepare_game_translation,
            translation::translate_game_again,
            translation::pause_game_translation,
            translation::check_translation_pack,
            translation::read_translated_works,
            translation::download_translation_pack,
            commands::open_library_media_session,
            commands::open_library_audio_source,
            commands::read_library_audio_source,
            commands::read_library_audio_list,
            commands::save_library_audio_list,
            commands::read_library_audio_lengths,
            commands::read_library_audio_files,
            commands::list_library_media_items,
            commands::read_library_audio_waveform,
            commands::read_library_audio_subtitles,
            commands::read_library_audio_subtitle_pack,
            commands::fetch_library_audio_subtitle_pack,
            commands::correct_library_audio_subtitles,
            commands::settle_library_subtitle_corrections,
            audio_panel::open_audio_panel,
            audio_panel::close_audio_panel,
            audio_panel::set_audio_panel_on_top,
            audio_panel::begin_audio_panel_drag,
            audio_panel::follow_audio_panel_drag,
            audio_panel::end_audio_panel_drag,
            mini_player::read_mini_player,
            mini_player::show_mini_player,
            mini_player::hide_mini_player,
            mini_player::send_mini_player,
            mini_player::send_mini_player_track,
            mini_player::watch_main_window_minimized,
            made_subtitles::read_made_subtitles,
            made_subtitles::make_audio_subtitles,
            made_subtitles::pause_made_subtitles,
            made_subtitles::resume_made_subtitles,
            made_subtitles::cancel_made_subtitles,
            made_subtitles::translate_made_subtitles_again,
            made_subtitles::read_subtitle_words,
            made_subtitles::save_subtitle_words,
            commands::open_personalized_voice_queue,
            commands::update_library_media_progress,
            commands::update_library_media_queue_settings,
            commands::close_library_media_session,
            commands::read_video_backend,
            commands::read_video_subtitles,
            commands::open_native_video,
            commands::update_native_video_viewport,
            commands::control_native_video,
            commands::close_native_video,
            commands::open_video_externally,
            commands::select_media_player,
            commands::play_in_player,
            commands::select_catalog_package,
            commands::inspect_catalog_package,
            commands::start_catalog_import,
            commands::cancel_catalog_import,
            commands::read_catalog_import_progress,
            commands::list_catalog_generations,
            commands::activate_catalog_generation,
            commands::remove_catalog_generation,
            commands::read_window_metrics,
            commands::resize_window,
            render_recovery::recover_webview_rendering,
            commands::maximize_window,
            support::read_support_status,
            support::acknowledge_unclean_shutdown,
            support::record_frontend_fault,
            support::save_support_bundle,
            support::open_support_issue,
            support::open_support_project,
            read_only_navigation::read_current_read_only_deep_links,
        ])
        .on_window_event(|window, event| {
            #[cfg(desktop)]
            if window.label() == audio_panel::AUDIO_PANEL_LABEL {
                audio_panel::on_window_event(window, event);
                return;
            }
            if window.label() != "main" {
                return;
            }
            let Some(state) = window.app_handle().try_state::<AppState>() else {
                return;
            };
            let result = match event {
                tauri::WindowEvent::Moved(_)
                | tauri::WindowEvent::Resized(_)
                | tauri::WindowEvent::ScaleFactorChanged { .. } => {
                    state.native_video.reposition_active(window.app_handle())
                }
                tauri::WindowEvent::CloseRequested { api, .. } => {
                    api.prevent_close();
                    if !launch::ask_before_closing(
                        window.app_handle(),
                        &state.launch,
                        &state.close_question,
                    ) {
                        launch::close_now(window.app_handle());
                    }
                    Ok(())
                }
                tauri::WindowEvent::Destroyed => {
                    state.native_video.close_all(window.app_handle())
                }
                _ => Ok(()),
            };
            if let Err(error) = result {
                log::warn!(target: "dla::media", "event=native_video_window_sync_failed error={error}");
            }
        })
        .build(context)
        .expect("error while building Tauri application");
    app.run(|app, event| {
        if matches!(event, tauri::RunEvent::Ready) {
            read_only_navigation::signal_runtime_ready(app);
        }
        #[cfg(all(feature = "chromium", target_os = "linux"))]
        if matches!(event, tauri::RunEvent::ExitRequested { .. }) {
            chromium::stop_taking_starts(app);
        }
        #[cfg(desktop)]
        if matches!(event, tauri::RunEvent::ExitRequested { .. }) {
            audio_panel::save_on_exit(app);
        }
        #[cfg(desktop)]
        if matches!(
            event,
            tauri::RunEvent::Exit | tauri::RunEvent::ExitRequested { .. }
        ) {
            mini_player::end_on_exit(app);
        }
        if matches!(event, tauri::RunEvent::Exit | tauri::RunEvent::ExitRequested { .. })
            && let Some(support) = app.try_state::<SupportRuntime>()
            && support.mark_clean_shutdown()
        {
            log::info!(target: "dla::lifecycle", "event=clean_shutdown run_id={}", support.run_id());
        }
    });
}

/// SIGINT and SIGTERM end the launcher the way closing the window does, so
/// the shutdown is recorded as clean. A signal handler may only write to a
/// pipe; a thread of its own reads it and asks the app to exit. CEF installs
/// Chromium's handlers while it starts and its runtime puts the earlier
/// disposition back afterwards, so these stay in place on both builds.
#[cfg(target_os = "linux")]
fn install_linux_termination_handlers(app: &tauri::AppHandle) {
    use std::sync::atomic::{AtomicI32, Ordering};

    static WRITE_END: AtomicI32 = AtomicI32::new(-1);
    extern "C" fn on_signal(signal: libc::c_int) {
        let fd = WRITE_END.load(Ordering::Acquire);
        if fd >= 0 {
            let byte = signal as u8;
            // SAFETY: write(2) is async-signal-safe and the pipe stays open for
            // the life of the process.
            unsafe { libc::write(fd, std::ptr::from_ref(&byte).cast(), 1) };
        }
    }

    let mut ends = [0 as libc::c_int; 2];
    // SAFETY: `ends` has room for the two descriptors pipe2 fills in.
    if unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        log::warn!(
            target: "dla::lifecycle",
            "event=termination_handlers_unavailable error={}",
            std::io::Error::last_os_error()
        );
        return;
    }
    WRITE_END.store(ends[1], Ordering::Release);
    for signal in [libc::SIGINT, libc::SIGTERM] {
        // SAFETY: a zeroed sigaction is a valid one to fill in, and the handler
        // only writes to the pipe.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            libc::sigaction(signal, &action, std::ptr::null_mut());
        }
    }

    let app = app.clone();
    let read_end = ends[0];
    let spawned = std::thread::Builder::new()
        .name("dla-termination".to_owned())
        .spawn(move || {
            let mut byte = 0u8;
            loop {
                // SAFETY: `byte` is a one-byte buffer for the pipe's read end.
                let read = unsafe { libc::read(read_end, std::ptr::from_mut(&mut byte).cast(), 1) };
                if read == 1 {
                    break;
                }
                if read < 0
                    && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
                {
                    continue;
                }
                return;
            }
            let signal = i32::from(byte);
            if let Some(support) = app.try_state::<SupportRuntime>() {
                log::info!(
                    target: "dla::lifecycle",
                    "event=termination_requested signal={signal} run_id={}",
                    support.run_id()
                );
                if support.mark_clean_shutdown() {
                    log::info!(target: "dla::lifecycle", "event=clean_shutdown run_id={}", support.run_id());
                }
            }
            let exiting = app.clone();
            let _ = app.run_on_main_thread(move || exiting.exit(0));
        });
    if let Err(error) = spawned {
        log::warn!(target: "dla::lifecycle", "event=termination_handlers_unavailable error={error}");
    }
}

#[cfg(all(target_os = "linux", not(feature = "chromium")))]
fn enable_media_protocol_cors(app: &tauri::App) -> tauri::Result<()> {
    use webkit2gtk::{SecurityManagerExt, WebContextExt, WebViewExt};

    if let Some(main_webview) = app.get_webview_window("main") {
        main_webview.with_webview(|webview| {
            if let Some(context) = webview.inner().context()
                && let Some(security_manager) = context.security_manager()
            {
                security_manager.register_uri_scheme_as_cors_enabled("dla-media");
                security_manager.register_uri_scheme_as_local("dla-video");
                security_manager.register_uri_scheme_as_secure("dla-video");
                security_manager.register_uri_scheme_as_cors_enabled("dla-video");
                security_manager.register_uri_scheme_as_local("dla-subtitle");
                security_manager.register_uri_scheme_as_secure("dla-subtitle");
                security_manager.register_uri_scheme_as_cors_enabled("dla-subtitle");
                security_manager.register_uri_scheme_as_cors_enabled("dla-cover");
            }
        })?;
    }
    Ok(())
}

#[cfg(desktop)]
fn reveal_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let main_window = window.clone();
        let _ = window.run_on_main_thread(move || {
            #[cfg(all(target_os = "linux", not(feature = "chromium")))]
            {
                use gtk::prelude::{GtkWindowExt, WidgetExt};

                if let Ok(native_window) = main_window.gtk_window() {
                    native_window.show_all();
                    native_window.present();
                }
            }
            #[cfg(any(not(target_os = "linux"), feature = "chromium"))]
            {
                let _ = main_window.show();
                let _ = main_window.unminimize();
                let _ = main_window.set_focus();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn content_security_policy_allows_private_audio_materialization() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).expect("Tauri config");
        let security = &config["app"]["security"];
        for field in ["csp", "devCsp"] {
            let policy = security[field].as_str().expect("content security policy");
            let connect = policy
                .split(';')
                .find(|directive| directive.trim_start().starts_with("connect-src "))
                .expect("connect-src directive");
            assert!(connect.contains("dla-media:"));
            assert!(connect.contains("http://dla-media.localhost"));
            let media = policy
                .split(';')
                .find(|directive| directive.trim_start().starts_with("media-src "))
                .expect("media-src directive");
            assert!(media.contains("blob:"));
            // The in-page player's <track> elements load through dla-subtitle.
            assert!(media.contains("dla-subtitle:"));
            assert!(media.contains("http://dla-subtitle.localhost"));
        }
    }

    #[test]
    fn linux_release_targets_exclude_the_unverified_appimage() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.linux.conf.json")).expect("Linux config");
        assert_eq!(
            config["bundle"]["targets"],
            serde_json::json!(["deb", "rpm"])
        );
    }
}
