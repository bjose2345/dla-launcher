import type {
  AddonNeed,
  ArchiveRetentionPolicy,
  AudioWaveform,
  FileNameReport,
  GameCheats,
  GameFixProgress,
  GameFixView,
  GameSaves,
  Installation,
  InstallationHealthReport,
  InstallationImage,
  InstallationReviewRequest,
  LaunchActivity,
  LauncherCloseRequest,
  LaunchOptions,
  LaunchOptionsRequest,
  MediaPlayerKind,
  LibraryAddon,
  LibraryGateway,
  LibraryShelves,
  LocalPersonalization,
  MaintenanceCleanupReport,
  MediaSession,
  MissingRuntime,
  OldVersion,
  MediaSessionItem,
  NativeVideoControlRequest,
  NativeVideoState,
  NativeVideoSubtitle,
  OpenNativeVideoResponse,
  NativeVideoRectangle,
  NativeVideoViewport,
  OpenNativeVideoRequest,
  OwnWorkDetails,
  PackageDestinationConflictPolicy,
  PackageDestinationPreview,
  PackagePreparationProgress,
  PreparedPackageInstallation,
  QuickExitOffer,
  SaveOwnWorkDetailsRequest,
  SelectedInstallationDestination,
  StartProgramChoice,
  UpdateMediaProgressRequest,
  UpdateMediaQueueSettingsRequest,
  WorkAddons,
  WorkPreference,
  WorkPreferenceKind,
} from "@dla-launcher/shared-ui/library";
import type { FileNameGateway } from "@dla-launcher/shared-ui/preferences";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";
import { cacheCatalogWork } from "./catalogArtwork";

export const tauriLibraryGateway: LibraryGateway = {
  readShelves(): Promise<LibraryShelves> {
    return invoke("read_library_shelves");
  },
  readWorkPreference(workCode: string): Promise<WorkPreference | null> {
    return invoke("read_work_preference", { workCode });
  },
  listWorkPreferences(): Promise<WorkPreference[]> {
    return invoke("list_work_preferences");
  },
  replaceWorkPreference(
    workCode: string,
    preference: WorkPreferenceKind | null,
  ): Promise<WorkPreference | null> {
    return invoke("replace_work_preference", { workCode, preference });
  },
  async readLocalPersonalization(): Promise<LocalPersonalization> {
    const personalization = await invoke<LocalPersonalization>("read_local_personalization");
    return {
      ...personalization,
      favorites: personalization.favorites.map(cacheCatalogWork),
      becauseYou: personalization.becauseYou.map((item) => ({
        ...item,
        work: cacheCatalogWork(item.work),
      })),
      voiceMix: personalization.voiceMix.map((item) => ({
        ...item,
        work: cacheCatalogWork(item.work),
      })),
    };
  },
  listInstallations(): Promise<Installation[]> {
    return invoke("list_library_installations");
  },
  listInstallationsForWork(workCode: string): Promise<Installation[]> {
    return invoke("list_library_installations_for_work", { workCode });
  },
  readInstallation(installationId: string): Promise<Installation> {
    return invoke("read_library_installation", { installationId });
  },
  saveReview(request: InstallationReviewRequest): Promise<Installation> {
    return invoke("save_library_installation_review", { request });
  },
  selectInstallationDestination(): Promise<SelectedInstallationDestination | null> {
    return invoke("select_installation_destination");
  },
  inspectPackageDestination(
    installationId: string,
    destinationAccessHandle: string,
  ): Promise<PackageDestinationPreview> {
    return invoke("inspect_package_destination", { installationId, destinationAccessHandle });
  },
  selectInstallationLocation(): Promise<SelectedInstallationDestination | null> {
    return invoke("select_installation_location");
  },
  readPreparedPackage(installationId: string): Promise<PreparedPackageInstallation | null> {
    return invoke("read_prepared_package", { installationId });
  },
  readPreparedPackages(installationIds: string[]): Promise<PreparedPackageInstallation[]> {
    return invoke("read_prepared_packages", { installationIds });
  },
  readInstallationHealth(installationId: string): Promise<InstallationHealthReport> {
    return invoke("read_installation_health", { installationId });
  },
  readInstallationHealths(installationIds: string[]): Promise<InstallationHealthReport[]> {
    return invoke("read_installation_healths", { installationIds });
  },
  verifyInstallation(installationId: string): Promise<InstallationHealthReport> {
    return invoke("verify_library_installation", { installationId });
  },
  locateInstallation(
    installationId: string,
    locationAccessHandle: string,
  ): Promise<InstallationHealthReport> {
    return invoke("locate_library_installation", { installationId, locationAccessHandle });
  },
  rescanInstallation(installationId: string): Promise<InstallationHealthReport> {
    return invoke("rescan_library_installation", { installationId });
  },
  repairInstallation(installationId: string): Promise<InstallationHealthReport> {
    return invoke("repair_library_installation", { installationId });
  },
  removeInstallation(installationId: string): Promise<void> {
    return invoke("remove_library_installation", { installationId });
  },
  uninstallInstallation(installationId: string): Promise<void> {
    return invoke("uninstall_library_installation", { installationId });
  },
  openInstallationFolder: __DLA_TARGET_PLATFORM__ === "android"
    ? undefined
    : (installationId: string): Promise<void> => invoke("open_installation_folder", { installationId }),
  readLaunchOptions: __DLA_TARGET_PLATFORM__ === "android"
    ? undefined
    : (installationId: string): Promise<LaunchOptions> => invoke("read_launch_options", { installationId }),
  saveLaunchOptions: __DLA_TARGET_PLATFORM__ === "android"
    ? undefined
    : (installationId: string, options: LaunchOptionsRequest): Promise<LaunchOptions> =>
      invoke("save_launch_options", { installationId, options }),
  selectMediaPlayer: __DLA_TARGET_PLATFORM__ === "android"
    ? undefined
    : (): Promise<string | null> => invoke("select_media_player"),
  playInPlayer: __DLA_TARGET_PLATFORM__ === "android"
    ? undefined
    : (installationId: string, kind: MediaPlayerKind, ordinal: number | null): Promise<void> =>
      invoke("play_in_player", { installationId, kind, ordinal }),
  openWebsite: __DLA_TARGET_PLATFORM__ === "android" ? undefined : (url: string) => openUrl(url),
  cleanupMaintenance(): Promise<MaintenanceCleanupReport> {
    return invoke("cleanup_library_maintenance");
  },
  checkFileNames: __DLA_TARGET_PLATFORM__ === "android"
    ? undefined
    : (installationId: string): Promise<FileNameReport> => invoke("check_library_file_names", { installationId }),
  fixFileNames: __DLA_TARGET_PLATFORM__ === "android"
    ? undefined
    : (installationId: string): Promise<FileNameReport> => invoke("fix_library_file_names", { installationId }),
  launchInstallation(installationId: string): Promise<LaunchActivity> {
    return invoke("launch_library_installation", { installationId });
  },
  stopLaunch(activityId: string): Promise<LaunchActivity> {
    return invoke("stop_library_launch", { activityId });
  },
  readQuickExitOffer: __DLA_TARGET_PLATFORM__ === "android"
    ? undefined
    : (activityId: string): Promise<QuickExitOffer> => invoke("read_quick_exit_offer", { activityId }),
  tryNextProgram: __DLA_TARGET_PLATFORM__ === "android"
    ? undefined
    : (installationId: string): Promise<LaunchActivity> => invoke("try_next_library_program", { installationId }),
  undoRememberedStart: __DLA_TARGET_PLATFORM__ === "android"
    ? undefined
    : (installationId: string): Promise<boolean> => invoke("undo_remembered_start", { installationId }),
  readStartPrograms: __DLA_TARGET_PLATFORM__ === "android"
    ? undefined
    : (installationId: string): Promise<StartProgramChoice> => invoke("read_start_programs", { installationId }),
  readWorkAddons: (workCode: string): Promise<WorkAddons> => invoke("read_work_addons", { workCode }),
  readLibraryAddons: (): Promise<LibraryAddon[]> => invoke("read_library_addons"),
  readAddonNeeds: (workCodes: string[]): Promise<AddonNeed[]> => invoke("read_addon_needs", { workCodes }),
  hasInstallationReadme: __DLA_TARGET_PLATFORM__ === "android"
    ? undefined
    : (installationId: string): Promise<boolean> => invoke("has_installation_readme", { installationId }),
  openInstallationReadme: __DLA_TARGET_PLATFORM__ === "android"
    ? undefined
    : (installationId: string): Promise<void> => invoke("open_installation_readme", { installationId }),
  readGameCheats: __DLA_TARGET_PLATFORM__ === "android"
    ? undefined
    : (installationId: string): Promise<GameCheats> => invoke("read_game_cheats", { installationId }),
  turnOnGameCheats(installationId: string): Promise<GameCheats> {
    return invoke("turn_on_game_cheats", { installationId });
  },
  turnOffGameCheats(installationId: string): Promise<GameCheats> {
    return invoke("turn_off_game_cheats", { installationId });
  },
  setGameCheat(installationId: string, cheat: string, on: boolean): Promise<GameCheats> {
    return invoke("set_game_cheat", { installationId, cheat, on });
  },
  checkCheatSheets(installationId: string): Promise<GameCheats> {
    return invoke("check_cheat_sheets", { installationId });
  },
  readMissingRuntime: __DLA_TARGET_PLATFORM__ === "android"
    ? undefined
    : (installationId: string): Promise<MissingRuntime | null> => invoke("read_missing_runtime", { installationId }),
  installMissingRuntime(installationId: string): Promise<MissingRuntime | null> {
    return invoke("install_missing_runtime", { installationId });
  },
  readWindowsOnly: __DLA_TARGET_PLATFORM__ === "android"
    ? undefined
    : (installationId: string): Promise<boolean> => invoke("read_windows_only", { installationId }),
  readGameFix: __DLA_TARGET_PLATFORM__ === "android"
    ? undefined
    : (installationId: string): Promise<GameFixView> => invoke("read_game_fix", { installationId }),
  applyGameFix: __DLA_TARGET_PLATFORM__ === "android"
    ? undefined
    : (installationId: string, letter: string): Promise<GameFixProgress> =>
        invoke("apply_game_fix", { installationId, letter }),
  undoGameFix: __DLA_TARGET_PLATFORM__ === "android"
    ? undefined
    : (installationId: string): Promise<GameFixProgress> => invoke("undo_game_fix", { installationId }),
  subscribeGameFixProgress: __DLA_TARGET_PLATFORM__ === "android"
    ? undefined
    : (listener: (progress: GameFixProgress) => void): Promise<() => void> =>
        listen<GameFixProgress>("game-fix-progress", (event) => listener(event.payload)),
  listOldVersions: __DLA_TARGET_PLATFORM__ === "android"
    ? undefined
    : (installationId: string): Promise<OldVersion[]> => invoke("list_old_versions", { installationId }),
  deleteOldVersion(installationId: string, folder: string): Promise<OldVersion[]> {
    return invoke("delete_old_version", { installationId, folder });
  },
  readGameSaves: __DLA_TARGET_PLATFORM__ === "android"
    ? undefined
    : (installationId: string): Promise<GameSaves> => invoke("read_game_saves", { installationId }),
  backUpGameSaves(installationId: string, label: string): Promise<GameSaves> {
    return invoke("back_up_game_saves", { installationId, label });
  },
  restoreGameSaves(installationId: string, backupId: string): Promise<GameSaves> {
    return invoke("restore_game_saves", { installationId, backupId });
  },
  deleteGameSaveBackup(installationId: string, backupId: string): Promise<GameSaves> {
    return invoke("delete_game_save_backup", { installationId, backupId });
  },
  keepGameSaveBackup(installationId: string, backupId: string, kept: boolean, label: string): Promise<GameSaves> {
    return invoke("keep_game_save_backup", { installationId, backupId, kept, label });
  },
  setGameSavesAfterPlaying(installationId: string, on: boolean): Promise<GameSaves> {
    return invoke("set_game_saves_after_playing", { installationId, on });
  },
  listRecentLaunches(limit: number): Promise<LaunchActivity[]> {
    return invoke("list_recent_launches", { limit });
  },
  subscribeLaunchActivity(listener: (activity: LaunchActivity) => void): Promise<() => void> {
    return listen<LaunchActivity>("launch-activity", (event) => listener(event.payload));
  },
  subscribeCloseRequest(listener: (request: LauncherCloseRequest) => void): Promise<() => void> {
    return listen<LauncherCloseRequest>("launcher-close-requested", (event) => listener(event.payload));
  },
  acknowledgeCloseRequest(): Promise<void> {
    return invoke("acknowledge_close_request");
  },
  closeLauncherAndGames(): Promise<void> {
    return invoke("close_launcher_and_games");
  },
  listInstallationLaunchHistory(
    installationId: string,
    limit: number,
  ): Promise<LaunchActivity[]> {
    return invoke("list_installation_launch_history", { installationId, limit });
  },
  resetPlayTime(installationId: string): Promise<void> {
    return invoke("reset_library_play_time", { installationId });
  },
  listMediaItems(installationId: string): Promise<MediaSessionItem[]> {
    return invoke("list_library_media_items", { installationId });
  },
  readAudioWaveform(
    installationId: string,
    ordinal: number,
    bucketCount: number,
  ): Promise<AudioWaveform> {
    return invoke("read_library_audio_waveform", {
      installationId,
      ordinal,
      bucketCount,
    });
  },
  openMediaSession(installationId: string): Promise<MediaSession> {
    return invoke("open_library_media_session", { installationId });
  },
  openPersonalizedVoiceQueue(): Promise<MediaSession> {
    return invoke("open_personalized_voice_queue");
  },
  readMediaSession(sessionId: string): Promise<MediaSession> {
    return invoke("read_library_media_session", { sessionId });
  },
  updateMediaProgress(request: UpdateMediaProgressRequest): Promise<MediaSession> {
    return invoke("update_library_media_progress", { request });
  },
  updateMediaQueueSettings(request: UpdateMediaQueueSettingsRequest): Promise<MediaSession> {
    return invoke("update_library_media_queue_settings", { request });
  },
  closeMediaSession(sessionId: string): Promise<MediaSession> {
    return invoke("close_library_media_session", { sessionId });
  },
  mediaAssetUrl(sessionId: string, ordinal: number): string {
    return convertFileSrc(`${sessionId}/${ordinal}`, "dla-media");
  },
  mediaThumbnailUrl(sessionId: string, ordinal: number): string {
    return `${convertFileSrc(`${sessionId}/${ordinal}`, "dla-media")}?thumbnail`;
  },
  listOwnWorkDetails(): Promise<OwnWorkDetails[]> {
    return invoke("list_own_work_details");
  },
  readOwnWorkDetails(installationId: string): Promise<OwnWorkDetails | null> {
    return invoke("read_own_work_details", { installationId });
  },
  saveOwnWorkDetails(request: SaveOwnWorkDetailsRequest): Promise<OwnWorkDetails> {
    return invoke("save_own_work_details", { request });
  },
  listInstallationImages(installationId: string): Promise<InstallationImage[]> {
    return invoke("list_installation_images", { installationId });
  },
  importOwnWorkArtwork(installationId: string, relativePath: string): Promise<string> {
    return invoke("import_own_work_artwork", { request: { installationId, relativePath } });
  },
  importOwnWorkArtworkFile(installationId: string): Promise<string | null> {
    return invoke("import_own_work_artwork_file", { installationId });
  },
  ownWorkArtworkUrl(installationId: string, artworkId: string): string {
    return convertFileSrc(`artwork/${installationId}/${artworkId}`, "dla-media");
  },
  installationImageUrl(installationId: string, relativePath: string): string {
    return `${convertFileSrc(`installation/${installationId}/${relativePath}`, "dla-media")}?thumbnail`;
  },
  readVideoSubtitles(sessionId: string, ordinal: number): Promise<NativeVideoSubtitle[]> {
    return invoke("read_video_subtitles", { sessionId, ordinal });
  },
  videoSubtitleUrl(sessionId: string, ordinal: number, trackIndex: number): string {
    return convertFileSrc(`${sessionId}/${ordinal}/${trackIndex}`, "dla-subtitle");
  },
  openNativeVideo(request: OpenNativeVideoRequest): Promise<OpenNativeVideoResponse> {
    return invoke("open_native_video", { request });
  },
  updateNativeVideoViewport(
    sessionId: string,
    surfaceId: string,
    viewport: NativeVideoViewport,
    obstructions: NativeVideoRectangle[] = [],
  ): Promise<void> {
    return invoke("update_native_video_viewport", { sessionId, surfaceId, viewport, obstructions });
  },
  controlNativeVideo(request: NativeVideoControlRequest): Promise<void> {
    return invoke("control_native_video", { request });
  },
  closeNativeVideo(sessionId: string, surfaceId: string): Promise<void> {
    return invoke("close_native_video", { sessionId, surfaceId });
  },
  subscribeNativeVideoState(listener: (state: NativeVideoState) => void): Promise<() => void> {
    return listen<NativeVideoState>("native-video-state", (event) => listener(event.payload));
  },
  // The Chromium build's GStreamer surface draws nothing over the video, so the
  // page draws the player's bar; the webview window draws its own.
  nativeVideoChrome: __DLA_WEBVIEW__ === "chromium" ? "page" : "surface",
  // WebKitGTK cannot stream the protocol at all (ADR 0028). Chromium can: CEF
  // answers a Range request by skipping to its first byte through the scheme
  // handler's body, which the Tauri 3 runtime does with the launcher's patch
  // (tauri3/patches), so the media protocol's partial bodies satisfy a seek.
  audioDelivery: __DLA_WEBVIEW__ === "chromium" ? "stream" : "blob",
  documentDelivery: "stream",
  openVideoExternally: __DLA_TARGET_PLATFORM__ === "android"
    ? undefined
    : (sessionId: string, ordinal: number): Promise<void> => invoke("open_video_externally", { sessionId, ordinal }),
  startPackagePreparation(
    installationId: string,
    destinationAccessHandle: string,
    destinationConflictPolicy: PackageDestinationConflictPolicy,
    archiveRetention: ArchiveRetentionPolicy,
  ): Promise<PackagePreparationProgress> {
    return invoke("start_package_preparation", {
      installationId,
      destinationAccessHandle,
      destinationConflictPolicy,
      archiveRetention,
    });
  },
  cancelPackagePreparation(operationId: string): Promise<boolean> {
    return invoke("cancel_package_preparation", { operationId });
  },
  readPackagePreparationProgress(): Promise<PackagePreparationProgress | null> {
    return invoke("read_package_preparation_progress");
  },
  subscribePackagePreparationProgress(listener): Promise<() => void> {
    return listen<PackagePreparationProgress>("package-preparation-progress", (event) => {
      listener(event.payload);
    });
  },
};

/** Fixes file names an older install read wrongly, in every work, on desktop. */
export const tauriFileNameGateway: FileNameGateway | undefined = __DLA_TARGET_PLATFORM__ === "android"
  ? undefined
  : { fixAllFileNames: () => invoke("fix_all_library_file_names") };
