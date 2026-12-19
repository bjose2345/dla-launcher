import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { AlertTriangle, Check, Copy, Heart, LoaderCircle, Smartphone } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties } from "react";

import { errorMessage } from "../../app/errorMessage";
import { heldText } from "../../app/requestFailed";
import { useCopyFeedback } from "../../app/useCopyFeedback";
import { ImageGalleryModal } from "./ImageGalleryModal";
import { GalleryLayoutToggle, useGalleryLayout, WorkGallery } from "./WorkGallery";
import { RelatedWorks } from "./RelatedWorks";
import { catalogKeys } from "./catalogQueryKeys";
import { localizedName } from "./localizedNames";
import type {
  CatalogDetailGateway,
  CatalogFacetGroup,
  CatalogRom,
  CatalogWorkDetail,
  CatalogWorkUpdate,
} from "./types";
import { WorkAgeBadge } from "./WorkAgeBadge";
import { WorkFilesInfo } from "./WorkFilesInfo";
import { WorkDescription } from "./WorkDescription";
import { WorkDetailSection } from "./WorkDetailSection";
import {
  archiveTotals,
  dlsiteWorkUrl,
  formatArchiveSize,
  heroImageUrls,
  sampleImageChains,
} from "./workDetail";
import { WorkHeroImage } from "./WorkHeroImage";
import { WorkRatingPanel } from "./WorkRatingPanel";
import { WorkRecommendations } from "./WorkRecommendations";
import { usePresentation } from "../../preferences/PresentationProvider";
import { useCatalogFacetFilters } from "./CatalogFacetFiltersProvider";
import { setCatalogFacetState } from "./catalogFilters";
import { useHeroBackdropParallax, WorkHeroAmbient } from "./WorkHeroAmbient";
import { readInstallationLibraryAction, readWorkLibraryAction, type WorkLibraryAction } from "./workLibraryAction";
import { AddonRequiresRow } from "../library/AddonParts";
import { useWorkAddons } from "../library/addons";
import { playTimeLabel } from "../library/LibraryPlayTime";
import { lastPlayedDay } from "../library/libraryHome";
import { isMediaLaunchAction, mediaActionMessageKey } from "../library/mediaSession";
import { useMediaPlayback } from "../library/MediaPlaybackProvider";
import { MissingRuntimeNotice } from "../library/MissingRuntimeNotice";
import { WindowsOnlyChip, WindowsOnlyNotice } from "../library/WindowsOnlyNotice";
import type { LaunchActivity, LibraryGateway, WorkPreference } from "../library/types";
import { launchActivityIsActive } from "../library/types";
import { launchPollInterval } from "../library/ActiveLaunchPill";
import type { DeliveryGateway } from "../delivery/types";
import { workOnThisPcKey, type ScanInstallGateway, type WorkOnThisPc } from "../scanner/types";
import { GameUpdateNotice } from "../delivery/GameUpdateNotice";
import { WorkInstall } from "../delivery/WorkInstall";
import {
  WorkInstalledFromThisPc,
  WorkInstallFromThisPc,
  type ThisPcStarted,
} from "../delivery/WorkInstallFromThisPc";

interface WorkDetailPageProps {
  code: string;
  gateway: CatalogDetailGateway;
  libraryGateway: LibraryGateway;
  onBack: () => void;
  onOpenCatalog: () => void;
  onOpenWork: (code: string) => void;
  onOpenScanner: () => void;
  onOpenInstallation: (installationId: string, intent: "install" | "review") => void;
  onOpenMedia: (installationId: string) => void;
  onInstallAndroidApp?: (workCode: string) => void;
  /** Install from DLA, where the platform offers it. */
  deliveryGateway?: DeliveryGateway;
  /** Updates an installed game from an archive on this computer. */
  installs?: ScanInstallGateway;
  /** Opens the scan of the user's folder, to look for a game's newer archive. */
  onFindUpdateOnThisPc?: () => void;
  onOpenExternal: (url: string) => Promise<void>;
}

export function WorkDetailPage({
  code,
  gateway,
  libraryGateway,
  onBack,
  onOpenCatalog,
  onOpenWork,
  onOpenScanner,
  onOpenInstallation,
  onOpenMedia,
  onInstallAndroidApp,
  deliveryGateway,
  installs,
  onFindUpdateOnThisPc,
  onOpenExternal,
}: WorkDetailPageProps) {
  const { t } = usePresentation();
  const query = useQuery({
    queryKey: catalogKeys.work(code),
    queryFn: () => gateway.read(code),
  });

  if (query.isPending) return <WorkDetailLoading />;
  if (query.isError) {
    return (
      <main className="work-detail-state">
        <strong>{t("detail.loadFailed", { code })}</strong>
        <span>{t("common.technicalDetail", { detail: errorMessage(query.error) })}</span>
        <div>
          <button type="button" onClick={onBack}>{t("detail.back")}</button>
          <button type="button" onClick={() => void query.refetch()}>{t("detail.tryAgain")}</button>
        </div>
      </main>
    );
  }

  return (
    <WorkDetail
      key={query.data.code}
      work={query.data}
      gateway={gateway}
      libraryGateway={libraryGateway}
      onBack={onBack}
      onOpenCatalog={onOpenCatalog}
      onOpenWork={onOpenWork}
      onOpenScanner={onOpenScanner}
      onOpenInstallation={onOpenInstallation}
      onOpenMedia={onOpenMedia}
      onInstallAndroidApp={onInstallAndroidApp}
      deliveryGateway={deliveryGateway}
      installs={installs}
      onFindUpdateOnThisPc={onFindUpdateOnThisPc}
      onOpenExternal={onOpenExternal}
    />
  );
}

function WorkDetail({
  work,
  gateway,
  libraryGateway,
  onBack,
  onOpenCatalog,
  onOpenWork,
  onOpenScanner,
  onOpenInstallation,
  onOpenMedia,
  onInstallAndroidApp,
  deliveryGateway,
  installs,
  onFindUpdateOnThisPc,
  onOpenExternal,
}: {
  work: CatalogWorkDetail;
  gateway: CatalogDetailGateway;
  libraryGateway: LibraryGateway;
  onBack: () => void;
  onOpenCatalog: () => void;
  onOpenWork: (code: string) => void;
  onOpenScanner: () => void;
  onOpenInstallation: (installationId: string, intent: "install" | "review") => void;
  onOpenMedia: (installationId: string) => void;
  onInstallAndroidApp?: (workCode: string) => void;
  deliveryGateway?: DeliveryGateway;
  installs?: ScanInstallGateway;
  onFindUpdateOnThisPc?: () => void;
  onOpenExternal: (url: string) => Promise<void>;
}) {
  const { locale, theme, t } = usePresentation();
  const queryClient = useQueryClient();
  const { setFilters } = useCatalogFacetFilters();
  const preferEnglish = locale !== "ja-JP";
  const sourceUrl = dlsiteWorkUrl(work);
  const [sourceError, setSourceError] = useState("");
  const [galleryIndex, setGalleryIndex] = useState<number | null>(null);
  const recommendations = useQuery({
    queryKey: catalogKeys.recommendations(work.code),
    queryFn: () => gateway.readRecommendations(work.code),
    staleTime: 5 * 60 * 1_000,
  });
  const preference = useQuery({
    queryKey: ["library", "preference", work.code],
    queryFn: () => libraryGateway.readWorkPreference(work.code),
  });
  const favorite = preference.data?.preference === "favorite";
  const replaceFavorite = useMutation({
    mutationFn: () => libraryGateway.replaceWorkPreference(
      work.code,
      favorite ? null : "favorite",
    ),
    onSuccess: (updated) => {
      queryClient.setQueryData<WorkPreference | null>(
        ["library", "preference", work.code],
        updated,
      );
    },
    onSettled: async () => {
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: ["library", "preference", work.code] }),
        queryClient.invalidateQueries({ queryKey: ["library", "personalization"] }),
      ]);
    },
  });
  const heroRef = useHeroBackdropParallax();
  const galleryRoot = useRef<HTMLDivElement>(null);
  const gallery = useGalleryLayout(galleryRoot);
  const sampleImages = useMemo(() => sampleImageChains(work.sampleImageUrls), [work.sampleImageUrls]);
  const galleryImages = useMemo(
    () => [heroImageUrls(work), ...sampleImages].filter((chain) => chain.length > 0),
    [sampleImages, work],
  );
  const openSource = async () => {
    if (!sourceUrl) return;
    setSourceError("");
    try {
      await onOpenExternal(sourceUrl);
    } catch (error) {
      setSourceError(errorMessage(error));
    }
  };
  const openFacet = useCallback((group: CatalogFacetGroup, key: string) => {
    if (!key.trim()) return;
    setFilters((current) => setCatalogFacetState(current, group, key, "include"));
    onOpenCatalog();
  }, [onOpenCatalog, setFilters]);
  const releaseYear = /^\d{4}/.exec(work.releaseDate)?.[0] ?? "";
  const archive = useMemo(() => archiveTotals(work.roms), [work.roms]);
  const addons = useWorkAddons(libraryGateway, work.code);
  const installedRelated = useMemo(
    () => new Set(addons.installedRelated.map((code) => code.toLocaleLowerCase())),
    [addons.installedRelated],
  );
  return (
    <main className="work-detail-shell">
      <div className="work-detail-content">
        <section className="work-detail-hero" ref={heroRef}>
          <span className="work-hero-corner work-hero-corner-br" aria-hidden="true" />
          <div className="work-hero-stage">
            <span className="work-hero-corner work-hero-corner-tl" aria-hidden="true" />
            <button className="work-detail-back" type="button" onClick={onBack} aria-label={t("detail.back")}>
              <span aria-hidden="true">←</span>
            </button>
            <WorkHeroImage title={work.title} urls={heroImageUrls(work)} onOpen={() => setGalleryIndex(0)} />
          </div>
          <WorkHeroAmbient theme={theme} />
          <div className="work-detail-copy">
            <span className="work-panel-tab work-hero-enter work-hero-enter-1">
              {t("detail.resume")} <small>{t("detail.resumeSecondary")}</small>
            </span>
            <section className="work-resume-panel work-hero-enter work-hero-enter-1">
              <div className="work-title-line">
                <h1>{work.title}</h1>
                <div className="work-title-tools">
                  <button
                    className={`work-favorite-button${favorite ? " is-favorite" : ""}`}
                    type="button"
                    disabled={preference.isPending || replaceFavorite.isPending}
                    title={favorite ? t("detail.removeFavorite") : t("detail.addFavorite")}
                    aria-label={favorite ? t("detail.removeFavorite") : t("detail.addFavorite")}
                    aria-pressed={favorite}
                    onClick={() => replaceFavorite.mutate()}
                  >
                    {replaceFavorite.isPending
                      ? <LoaderCircle className="app-spin" aria-hidden="true" />
                      : <Heart aria-hidden="true" />}
                    <span>{t("detail.favorite")}</span>
                  </button>
                  {releaseYear && (
                    <span className="work-release-level">LV.<strong>{releaseYear}</strong></span>
                  )}
                </div>
              </div>
              {replaceFavorite.error ? (
                <p className="work-favorite-error" role="alert">
                  {t("detail.favoriteFailed", { error: String(replaceFavorite.error) })}
                </p>
              ) : null}
              {work.titleEnglish && work.titleEnglish !== work.title && (
                <p className="work-title-english">{work.titleEnglish}</p>
              )}
              <p className="work-circle">
                {work.circles.length
                  ? work.circles.map((circle, index) => (
                    <span key={`${circle.name}:${index}`}>
                      {index > 0 && " · "}
                      <button
                        type="button"
                        title={t("detail.filterBy", { label: localizedName(circle.name, circle.nameEnglish, preferEnglish) })}
                        onClick={() => openFacet("circles", circle.name)}
                      >
                        {localizedName(circle.name, circle.nameEnglish, preferEnglish)}
                      </button>
                    </span>
                  ))
                  : t("detail.unknownCircle")}
                {work.latestUpdate && <small> · {t("detail.updated")} {work.latestUpdate.date}</small>}
              </p>
              <WorkCodeCopy code={work.code} />
              <WorkWindowsOnlyChip workCode={work.code} gateway={libraryGateway} />

              <AgeMetadataRow age={work.ageRating} label={t("facet.age")} onSelect={() => openFacet("ages", work.ageRating)} />
              <MetadataRow
                label={t("detail.supportedLanguages")}
                values={work.supportedLanguages.map((language) => ({ key: language.code, label: localizedName(language.name, language.nameEnglish, preferEnglish) }))}
                onSelect={(key) => openFacet("languages", key)}
                muted={!work.supportedLanguages.length}
              />
              <MetadataRow
                label={t("detail.productFormat")}
                tone="pink"
                values={work.categories.map((category) => ({ key: category.code, label: localizedName(category.name, category.nameEnglish, preferEnglish) }))}
                onSelect={(key) => openFacet("categories", key)}
              />
              {work.voiceActors.length > 0 && (
                <MetadataRow
                  label={t("facet.voiceActors")}
                  tone="secondary"
                  values={work.voiceActors.map((name) => ({ key: name, label: name }))}
                  onSelect={(key) => openFacet("voiceActors", key)}
                />
              )}
              <MetadataRow
                label={t("detail.fileFormat")}
                tone="blue"
                values={work.fileFormats.map((format) => ({ key: format.code, label: localizedName(format.name, format.nameEnglish, preferEnglish) }))}
                onSelect={(key) => openFacet("fileTypes", key)}
                muted={!work.fileFormats.length}
              />
              <MetadataRow
                label={t("detail.genre")}
                tone="red"
                values={work.tags.map((tag) => ({ key: tag.name, label: localizedName(tag.name, tag.nameEnglish, preferEnglish) }))}
                onSelect={(key) => openFacet("genres", key)}
              />
              <MetadataRow
                label={t("detail.miscellaneous")}
                tone="green"
                values={work.miscellanies.map((item) => ({ key: item.code, label: localizedName(item.name, item.nameEnglish, preferEnglish) }))}
                onSelect={(key) => openFacet("miscellanies", key)}
                muted={!work.miscellanies.length}
              />
            </section>

            <WorkRatingPanel rating={work.rating} />

            <span className="work-panel-tab work-hero-enter work-hero-enter-4">
              {t("detail.workData")} <small>{t("detail.workDataSecondary")}</small>
            </span>
            <dl className="work-data-panel work-hero-enter work-hero-enter-4">
              <DataRow label={t("detail.released")} value={work.releaseDate || t("detail.notCataloged")} />
              {work.latestUpdate && <DataRow label={t("detail.updated")} value={work.latestUpdate.date} />}
              {archive.bytes > 0 && (
                <DataRow label={t("detail.archiveSize")} value={formatArchiveSize(archive.bytes, locale)} />
              )}
              {archive.versions > 0 && (
                <DataRow label={t("detail.versions")} value={archive.versions.toLocaleString(locale)} />
              )}
              <WorkPlayedRows workCode={work.code} gateway={libraryGateway} />
              {addons.base ? <AddonRequiresRow base={addons.base} onOpenBase={onOpenWork} /> : null}
              <WorkLibraryRow
                workCode={work.code}
                gateway={libraryGateway}
                onOpen={(installationId) => onOpenInstallation(installationId, "review")}
              />
            </dl>

            <div className="work-source-actions work-hero-enter work-hero-enter-5">
              <button
                className="work-source-button"
                type="button"
                disabled={!sourceUrl}
                onClick={() => void openSource()}
              >
                {t(sourceUrl ? "detail.viewDlsite" : "detail.sourceUnavailable")} <span aria-hidden="true">→</span>
              </button>
              {onInstallAndroidApp ? (
                <button
                  className="work-local-button work-local-button-install"
                  type="button"
                  onClick={() => onInstallAndroidApp(work.code)}
                >
                  <Smartphone aria-hidden="true" />
                  {t("detail.installAndroidApp")}
                </button>
              ) : null}
              <WorkLocalActionButton
                workCode={work.code}
                workTitle={work.titleEnglish || work.title}
                latestUpdate={work.latestUpdate}
                updateBytes={newestReleaseBytes(work.roms, work.latestUpdate)}
                gateway={libraryGateway}
                deliveryGateway={deliveryGateway}
                installs={installs}
                onFindUpdateOnThisPc={onFindUpdateOnThisPc}
                onOpenScanner={onOpenScanner}
                onOpenInstallation={onOpenInstallation}
                onOpenMedia={onOpenMedia}
              />
            </div>
            {sourceError && (
              <p className="work-source-error" role="alert">
                {t("detail.sourceOpenFailed", { error: sourceError })}
              </p>
            )}
          </div>
        </section>

        <WorkDetailSection title={t("detail.relatedWorks")} count={work.relatedWorks.length}>
          <RelatedWorks works={work.relatedWorks} installed={installedRelated} onOpenWork={onOpenWork} />
        </WorkDetailSection>
        <WorkDetailSection title={t("detail.filesInfo")} count={work.roms.length}>
          <WorkFilesInfo workCode={work.code} roms={work.roms} releaseDate={work.releaseDate} gateway={gateway} />
        </WorkDetailSection>
        <WorkDetailSection
          title={t("detail.gallery")}
          count={sampleImages.length}
          headingAccessory={sampleImages.length >= 3
            ? <GalleryLayoutToggle layout={gallery.layout} onChange={gallery.change} />
            : undefined}
        >
          <div ref={galleryRoot}>
            <WorkGallery
              images={sampleImages}
              layout={gallery.layout}
              animate={gallery.animate}
              morphing={gallery.morphing}
              onOpen={(index) => setGalleryIndex(index + 1)}
            />
          </div>
        </WorkDetailSection>
        <WorkDescription descriptions={work.descriptions} onOpenExternal={onOpenExternal} />
        <WorkRecommendations
          recommendations={recommendations.data}
          loading={recommendations.isPending}
          onOpenWork={onOpenWork}
        />
      </div>
      <ImageGalleryModal
        images={galleryImages}
        openIndex={galleryIndex}
        title={work.titleEnglish || work.title}
        onClose={() => setGalleryIndex(null)}
        onOpenOriginal={onOpenExternal}
      />
    </main>
  );
}

function useWorkLibraryAction(gateway: LibraryGateway, workCode?: string, libraryEntry?: string) {
  return useQuery({
    queryKey: ["library", "work-action", workCode ?? `installation:${libraryEntry}`],
    queryFn: () => (workCode
      ? readWorkLibraryAction(gateway, workCode)
      : readInstallationLibraryAction(gateway, libraryEntry!)),
  });
}

/** The entry a work's Play starts as a program: only those have launches and play time. */
function launchedInstallation(action: WorkLibraryAction | null): string | null {
  return action?.kind === "play" && !isMediaLaunchAction(action.action) ? action.installationId : null;
}

function installationLaunchesKey(installationId: string | null) {
  return ["library", "launches", "installation", installationId] as const;
}

function useInstallationLaunches(gateway: LibraryGateway, installationId: string | null) {
  return useQuery({
    queryKey: installationLaunchesKey(installationId),
    queryFn: () => installationId
      ? gateway.listInstallationLaunchHistory(installationId, 8)
      : Promise.resolve([]),
    enabled: installationId !== null,
    refetchInterval: (launchQuery) => launchQuery.state.data?.some((activity) => (
      launchActivityIsActive(activity.status)
    )) ? launchPollInterval(launchQuery.state.data, Boolean(gateway.subscribeLaunchActivity)) : false,
  });
}

/** How long a work was played and when last, as rows of its data table. */
export function WorkPlayedRows({
  workCode,
  installationId: libraryEntry,
  gateway,
}: {
  workCode?: string;
  installationId?: string;
  gateway: LibraryGateway;
}) {
  const { locale, showPlayTime, t } = usePresentation();
  const queryClient = useQueryClient();
  const action = useWorkLibraryAction(gateway, workCode, libraryEntry).data ?? null;
  const installationId = showPlayTime ? launchedInstallation(action) : null;
  const shelves = useQuery({
    queryKey: ["library", "shelves"],
    queryFn: () => gateway.readShelves(),
    enabled: installationId !== null,
  });
  const launches = useInstallationLaunches(gateway, installationId);
  const running = launches.data?.some((activity) => launchActivityIsActive(activity.status)) ?? false;
  const wasRunning = useRef(false);
  useEffect(() => {
    // Play time is a sum over ended launches: it changes when one ends.
    if (wasRunning.current && !running) {
      void queryClient.invalidateQueries({ queryKey: ["library", "shelves"] });
    }
    wasRunning.current = running;
  }, [queryClient, running]);
  const totals = shelves.data?.launchTotals.find((entry) => entry.installationId === installationId);
  if (!installationId || (!totals && !running)) return null;
  const day = totals ? lastPlayedDay(totals.lastStartedAt, new Date()) : null;
  const last = running
    ? t("detail.playedNow")
    : day === "today"
      ? t("detail.playedToday")
      : day === "yesterday"
        ? t("detail.playedYesterday")
        : new Date(totals!.lastStartedAt).toLocaleDateString(locale, {
          day: "numeric",
          month: "short",
          year: "numeric",
        });
  return (
    <>
      {totals ? <DataRow label={t("detail.played")} value={playTimeLabel(totals.totalDurationMs, t)} /> : null}
      <DataRow label={t("detail.lastPlayed")} value={last} running={running} />
    </>
  );
}

/** "Windows only" beside the work code, for the game Play starts, found by its code or its Library entry. */
export function WorkWindowsOnlyChip({
  workCode,
  installationId: libraryEntry,
  gateway,
}: {
  workCode?: string;
  installationId?: string;
  gateway: LibraryGateway;
}) {
  const action = useWorkLibraryAction(gateway, workCode, libraryEntry).data ?? null;
  return <WindowsOnlyChip installationId={launchedInstallation(action)} gateway={gateway} />;
}

/** The way from a work's page outside the Library to where the work is managed: the last row of its data table. */
export function WorkLibraryRow({
  workCode,
  gateway,
  onOpen,
}: {
  workCode: string;
  gateway: LibraryGateway;
  onOpen: (installationId: string) => void;
}) {
  const { t } = usePresentation();
  const action = useWorkLibraryAction(gateway, workCode).data ?? null;
  if (action?.kind !== "play" && action?.kind !== "installed") return null;
  return (
    <div className="work-data-wide">
      <dt>{t("detail.inLibrary")}</dt>
      <dd>
        <button
          className="work-library-link"
          type="button"
          aria-label={t("detail.openInLibrary")}
          onClick={() => onOpen(action.installationId)}
        >
          <span>{t("detail.related.open")}</span> <span aria-hidden="true">→</span>
        </button>
      </dd>
    </div>
  );
}

/** Play, read, install or review: what the Library can do for a work, found by its code or its Library entry. */
export function WorkLocalActionButton({
  workCode,
  workTitle,
  installationId: libraryEntry,
  latestUpdate,
  updateBytes,
  gateway,
  deliveryGateway,
  installs,
  onFindUpdateOnThisPc,
  onOpenScanner,
  onOpenInstallation,
  onOpenMedia,
}: {
  workCode?: string;
  /** The work's title, for the window that asks before an update. */
  workTitle?: string;
  installationId?: string;
  /** The catalog's newest release of the work, to offer an update of an installed game. */
  latestUpdate?: CatalogWorkUpdate | null;
  updateBytes?: number | null;
  gateway: LibraryGateway;
  deliveryGateway?: DeliveryGateway;
  installs?: ScanInstallGateway;
  onFindUpdateOnThisPc?: () => void;
  onOpenScanner: () => void;
  onOpenInstallation: (installationId: string, intent: "install" | "review") => void;
  onOpenMedia: (installationId: string) => void;
}) {
  const { t } = usePresentation();
  const playback = useMediaPlayback();
  const queryClient = useQueryClient();
  const query = useWorkLibraryAction(gateway, workCode, libraryEntry);
  const here = useWorkOnThisPc(installs, workCode, query.data?.kind);
  // A Library entry whose archive is gone is no copy: the page offers what it offers without one.
  const action: WorkLibraryAction | null = query.data?.kind === "install" && here.data
    && here.data.pending?.present === false && !here.data.copy
    ? { kind: "scan" }
    : query.data ?? null;
  const offersThisPc = (action?.kind === "scan" || action?.kind === "install")
    && Boolean(here.data?.pending?.present || here.data?.copy);
  const [startedHere, setStartedHere] = useState<{ workCode: string; started: ThisPcStarted } | null>(null);
  const thisPcStarted = startedHere && startedHere.workCode === workCode ? startedHere.started : null;
  const mediaAction = action?.kind === "play" && isMediaLaunchAction(action.action)
    ? action.action
    : null;
  const installationId = launchedInstallation(action);
  const historyKey = installationLaunchesKey(installationId);
  const history = useInstallationLaunches(gateway, installationId);
  const updateHistory = (updated: LaunchActivity) => {
    queryClient.setQueryData<LaunchActivity[]>(historyKey, (current) => [
      updated,
      ...(current ?? []).filter((activity) => activity.id !== updated.id),
    ]);
  };
  const launch = useMutation({
    mutationFn: (installationId: string) => gateway.launchInstallation(installationId),
    onSuccess: updateHistory,
    onSettled: () => queryClient.invalidateQueries({ queryKey: ["library", "launches"] }),
  });
  const stopLaunch = useMutation({
    mutationFn: (activityId: string) => gateway.stopLaunch(activityId),
    onSuccess: updateHistory,
    onSettled: () => queryClient.invalidateQueries({ queryKey: ["library", "launches"] }),
  });
  const activities = history.data?.length
    ? history.data
    : launch.data
      ? [launch.data]
      : [];
  const activeActivity = activities.find((activity) => launchActivityIsActive(activity.status)) ?? null;
  const latestActivity = activities[0] ?? null;
  const messageKey = query.isPending || here.isLoading
    ? "detail.checkingLibrary"
    : query.isError
      ? "detail.libraryUnavailable"
      : action?.kind === "install"
        ? "detail.install"
        : action?.kind === "review"
          ? "detail.reviewInstallation"
          : action?.kind === "play"
            ? mediaAction === null
              ? "detail.play"
              : mediaActionMessageKey(mediaAction)
            : action?.kind === "installed"
              ? "detail.installed"
              : "detail.scanToInstall";
  const operationError = launch.error ?? stopLaunch.error;
  const stopping = stopLaunch.isPending || activeActivity?.status === "stopping";
  const disabled = query.isPending
    || here.isLoading
    || query.isError
    || launch.isPending
    || stopping
    || activeActivity?.status === "starting"
    || action?.kind === "installed";
  const title = heldText(t, operationError) ?? (operationError
    ? t("detail.launchFailed", {
      error: errorMessage(operationError),
    })
    : undefined);
  const activate = () => {
    if (activeActivity?.status === "running") {
      if (!stopLaunch.isPending) stopLaunch.mutate(activeActivity.id);
      return;
    }
    if (!action || disabled) return;
    if (action.kind === "scan") onOpenScanner();
    else if (action.kind === "install") onOpenInstallation(action.installationId, "install");
    else if (action.kind === "review") onOpenInstallation(action.installationId, "review");
    else if (action.kind === "play" && mediaAction === "play_audio") {
      void playback.openWork(action.installationId);
    }
    else if (action.kind === "play" && mediaAction !== null) onOpenMedia(action.installationId);
    else if (action.kind === "play") launch.mutate(action.installationId);
  };

  const buttonKey = activeActivity?.status === "running"
    ? "detail.stop"
    : stopping
      ? "detail.stopping"
      : launch.isPending || activeActivity?.status === "starting"
        ? "detail.launching"
        : messageKey;
  const launchError = title ?? (latestActivity?.status === "failed"
    ? t("detail.launchFailed", { error: latestActivity.error ?? t("detail.launchUnknownError") })
    : "");

  return (
    <>
      {offersThisPc && installs && workCode && here.data ? (
        <WorkInstallFromThisPc
          workCode={workCode}
          workTitle={workTitle || workCode}
          here={here.data}
          installs={installs}
          progressGateway={gateway}
          deliveryGateway={deliveryGateway}
          started={thisPcStarted}
          onStarted={(started) => setStartedHere({ workCode, started })}
          onOpenInstallation={onOpenInstallation}
        />
      ) : (
        <>
          <button
            className={`work-local-button work-local-button-${action?.kind ?? "loading"}${launch.isPending || stopping ? " work-local-button-launching" : ""}`}
            type="button"
            disabled={disabled}
            title={title}
            aria-busy={launch.isPending || stopping}
            onClick={activate}
          >
            {t(buttonKey)} <span aria-hidden="true">→</span>
          </button>
          {deliveryGateway && action && workCode && (
            <WorkInstall
              workCode={workCode}
              workTitle={workTitle}
              gateway={deliveryGateway}
              installs={installs}
              hasLocalCopy={action.kind !== "scan" || here.isLoading}
              onOpenInstallation={(installationId) => onOpenInstallation(installationId, "review")}
            />
          )}
          {thisPcStarted && installs && workCode ? (
            <WorkInstalledFromThisPc
              workCode={workCode}
              started={thisPcStarted}
              installs={installs}
              progressGateway={gateway}
              onOpenInstallation={onOpenInstallation}
            />
          ) : null}
        </>
      )}
      {launchError && (
        <p className="work-launch-feedback is-error" role="alert">{launchError}</p>
      )}
      {installationId ? <WindowsOnlyNotice installationId={installationId} gateway={gateway} /> : null}
      {installationId ? <MissingRuntimeNotice installationId={installationId} gateway={gateway} /> : null}
      {installationId && workCode ? (
        <GameUpdateNotice
          installationId={installationId}
          workCode={workCode}
          workTitle={workTitle}
          latest={latestUpdate}
          downloadBytes={updateBytes}
          gateway={gateway}
          deliveryGateway={deliveryGateway}
          installs={installs}
          onFindOnThisPc={onFindUpdateOnThisPc ?? onOpenScanner}
        />
      ) : null}
    </>
  );
}

/**
 * What of a work can be installed from this PC, asked while the Library has
 * no installed copy of it. The answer follows the scan's findings and the
 * kind of Library action, so a new scan or a new entry asks again.
 */
function useWorkOnThisPc(
  installs: ScanInstallGateway | undefined,
  workCode: string | undefined,
  kind: WorkLibraryAction["kind"] | undefined,
) {
  const enabled = Boolean(installs?.findWorkOnThisPc && workCode && (kind === "scan" || kind === "install"));
  return useQuery<WorkOnThisPc>({
    queryKey: [...workOnThisPcKey(workCode ?? ""), kind ?? null],
    queryFn: () => installs!.findWorkOnThisPc!(workCode!),
    enabled,
    refetchOnMount: "always",
    // The offer stays while a new kind of action asks again, so it does not flash away mid-install.
    placeholderData: (previous, previousQuery) => (previousQuery?.queryKey[3] === workCode ? previous : undefined),
  });
}

/** The size of the archives of the catalog's newest release, when every one has a size. */
function newestReleaseBytes(roms: CatalogRom[], latest: CatalogWorkUpdate | null | undefined): number | null {
  if (!latest) return null;
  const sizes = roms
    .filter((rom) => rom.updateDate.slice(0, 10) === latest.date.slice(0, 10))
    .map((rom) => Number(rom.size));
  return sizes.length > 0 && sizes.every((size) => Number.isFinite(size) && size > 0)
    ? sizes.reduce((total, size) => total + size, 0)
    : null;
}

const METADATA_VISIBLE = 6;

function AgeMetadataRow({ age, label, onSelect }: { age: string; label: string; onSelect: () => void }) {
  const { t } = usePresentation();
  return (
    <div className="work-metadata-row tone-gold">
      <span className="work-metadata-label"><i aria-hidden="true" />{label}</span>
      <span className="work-metadata-values">
        {age.trim()
          ? (
            <button
              className="work-metadata-filter work-age-filter"
              type="button"
              title={t("detail.filterBy", { label: age })}
              onClick={onSelect}
            >
              <WorkAgeBadge age={age} />
            </button>
          )
          : <WorkAgeBadge age={age} />}
      </span>
    </div>
  );
}

export function MetadataRow({
  label,
  values,
  onSelect,
  tone = "neutral",
  muted = false,
  emptyLabel,
}: {
  label: string;
  values: Array<{ key: string; label: string }>;
  /** Filters the catalog by a chip; without it the chips are plain labels. */
  onSelect?: (key: string) => void;
  tone?: string;
  muted?: boolean;
  emptyLabel?: string;
}) {
  const { t } = usePresentation();
  const [expanded, setExpanded] = useState(false);
  const shown = values.length ? values : [{ key: "", label: emptyLabel ?? t("detail.notCataloged") }];
  // A long row shows its first chips and "+N more"; a row never folds just to
  // hide a single chip.
  const collapsible = shown.length > METADATA_VISIBLE + 1;
  const visible = collapsible && !expanded ? shown.slice(0, METADATA_VISIBLE) : shown;
  return (
    <div className={`work-metadata-row tone-${tone}`}>
      <span className="work-metadata-label"><i aria-hidden="true" />{label}</span>
      <span className="work-metadata-values">
        {visible.map((value, index) => value.key && !onSelect
          ? <span className="work-metadata-chip is-static" key={`${value.key}:${index}`}>{value.label}</span>
          : value.key && onSelect
          ? (
            <button
              className={`work-metadata-filter work-metadata-chip${index >= METADATA_VISIBLE ? " revealed" : ""}`}
              type="button"
              title={t("detail.filterBy", { label: value.label })}
              onClick={() => onSelect(value.key)}
              style={index >= METADATA_VISIBLE
                ? { "--reveal-delay": `${(index - METADATA_VISIBLE) * 25}ms` } as CSSProperties
                : undefined}
              key={`${value.key}:${index}`}
            >
              {value.label}
            </button>
          )
          : <span className={muted ? "muted" : ""} key={`empty:${index}`}>{value.label}</span>)}
        {collapsible && (
          <button
            className="work-metadata-more"
            type="button"
            aria-expanded={expanded}
            onClick={() => setExpanded((current) => !current)}
          >
            {expanded
              ? t("detail.showLess")
              : t("detail.showMore", { count: shown.length - METADATA_VISIBLE })}
          </button>
        )}
      </span>
    </div>
  );
}

/** The work code, copied with one click anywhere on the chip; the icon turns
 *  into a check for a moment, or a warning when the copy was refused, and
 *  screen readers hear which. */
export function WorkCodeCopy({ code }: { code: string }) {
  const { t } = usePresentation();
  const { result, copy } = useCopyFeedback();
  return (
    <>
      <button
        className={`work-code${result ? ` ${result}` : ""}`}
        type="button"
        title={t(result === "failed" ? "detail.copyFailed" : "detail.copyCode")}
        aria-label={`${t("detail.copyCode")}: ${code}`}
        onClick={() => copy(code)}
      >
        UID: {code}
        {result === "copied"
          ? <Check aria-hidden="true" />
          : result === "failed" ? <AlertTriangle aria-hidden="true" /> : <Copy aria-hidden="true" />}
      </button>
      <span className="screen-reader-only" aria-live="polite">
        {result === "copied" ? t("detail.codeCopied") : result === "failed" ? t("detail.copyFailed") : ""}
      </span>
    </>
  );
}

export function DataRow({ label, value, running }: { label: string; value: string; running?: boolean }) {
  return <div className={running ? "is-running" : undefined}><dt>{label}</dt><dd>{value}</dd></div>;
}

function WorkDetailLoading() {
  const { t } = usePresentation();
  return (
    <main className="work-detail-loading" aria-live="polite" aria-label={t("detail.loading")}>
      <div className="work-detail-loading-layout"><span /><span /></div>
      <div className="route-loading-overlay"><i /><strong>{t("detail.loading")}</strong></div>
    </main>
  );
}
