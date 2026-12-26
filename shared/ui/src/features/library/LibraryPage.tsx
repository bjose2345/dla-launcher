import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState, type CSSProperties, type Ref } from "react";
import {
  AlertTriangle,
  Square,
  Gamepad2,
  Languages,
  Library as LibraryIcon,
  ListChecks,
  LoaderCircle,
  Play,
  RefreshCw,
  ShieldAlert,
  Smartphone,
  Trash2,
  Wrench,
  X,
} from "lucide-react";

import type { AndroidAppGateway, AndroidAppRuntimeState, AndroidAppView } from "../../android-package";
import type { CatalogDetailGateway, CatalogWork } from "../catalog";
import { catalogKeys } from "../catalog/catalogQueryKeys";
import { localizedName, workTitle } from "../catalog/localizedNames";
import type { ScanInstallGateway } from "../scanner/types";
import type { SearchGateway } from "../search/types";
import { GameUpdateNotice } from "../delivery/GameUpdateNotice";
import type { DeliveryGateway } from "../delivery/types";
import { shownGamesKey } from "../translation/GameTranslationTab";
import { TranslatedWorksProvider } from "../translation/TranslatedWorks";
import type { TranslationGateway } from "../translation/types";
import { usePresentation } from "../../preferences/PresentationProvider";
import {
  LibraryCollection,
  type LibraryCollectionEntry,
} from "./LibraryCollection";
import { availableUpdate } from "./gameUpdate";
import { LibraryArtwork } from "./LibraryArtwork";
import { LibraryPersonalization } from "./LibraryPersonalization";
import { LibraryShelves } from "./LibraryShelves";
import { LibraryHomeBar } from "./LibraryHomeBar";
import { LibraryList } from "./LibraryTable";
import { filedKinds, gamesOfAddons, groupAddons } from "./libraryGroups";
import { effectiveIdentity } from "./libraryPresentation";
import { LibraryLensRail } from "./LibraryLensRail";
import { LibraryManageDrawer, type ManageTab } from "./LibraryManageDrawer";
import { LibraryCoverFlags } from "./LibraryCoverFlags";
import { LibraryWorkMenu } from "./LibraryWorkMenu";
import { GameFixNotice, useGameFix } from "./GameFixNotice";
import {
  addonBaseTitle,
  AddonFolderButtons,
  AddonForLine,
  AddonNotice,
  AddonReadmeButton,
  InstalledAddonsRow,
} from "./AddonParts";
import {
  AddonGameButton,
  AddonGameLine,
  AddonGameNotices,
  AddonGameQuestion,
  BaseButtonLabel,
  namedWorkTitle,
} from "./AddonGameParts";
import { addonIsIn, useAddonGame, useAddonsInGames } from "./addonGame";
import {
  addonPrimaryAction,
  useInstallationReadme,
  useLibraryAddons,
  useWorkAddons,
} from "./addons";
import { useWorkSizes, workTotals } from "./workSizes";
import { usePlaybackPart, usePlaybackReader } from "./MediaPlaybackProvider";
import { isReaderAction, useReader } from "./ReaderProvider";
import { mediaItemName } from "./mediaSession";
import { LibraryPlayed } from "./LibraryPlayTime";
import { OwnWorkDetailsProvider, useOwnWork } from "./ownWorkDetails";
import type { LibraryAddGateway } from "./libraryAdd";
import { LibraryAddButton, LibraryAddSheet, useLibraryAdd } from "./LibraryAddSheet";
import {
  featureTitleSize,
  featuredInstallationId,
  lastOpenedByInstallation,
  libraryContentKind,
  libraryDisplayCode,
  libraryDisplayCreator,
  libraryDisplayTitle,
  libraryReleaseDate,
  launchTotalsByInstallation,
  libraryLensCounts,
  matchesLibraryLens,
  readLibraryView,
  resumeForInstallation,
  resumePlaceLabel,
  writeLibraryView,
  type LibraryLens,
  type LibraryView,
} from "./libraryHome";
import {
  installationPrimaryAction,
  isMediaLaunchAction,
  mediaActionMessageKey,
} from "./mediaSession";
import type {
  InstallationHealthReport,
  LaunchActionKind,
  LaunchActivity,
  LibraryAddon,
  LibraryGateway,
  MediaPlayerKind,
  LocalPersonalization,
  MediaSessionItem,
  PreparedPackageInstallation,
} from "./types";
import { launchActivityIsActive } from "./types";
import { useWindowsOnly, useWindowsOnlyWorks, WindowsOnlyMessage, windowsOnlyKey } from "./WindowsOnlyNotice";
import { launchPollInterval } from "./ActiveLaunchPill";
import { pluralText } from "../../i18n/pluralText";
import { AnimatedDots } from "../../app/AnimatedDots";
import { requestFailedText } from "../../app/requestFailed";

export function LibraryPage({
  gateway,
  catalogGateway,
  searchGateway,
  installs,
  addGateway,
  manage,
  spotlight,
  onManage,
  onCloseManage,
  onOpenMedia,
  onOpenWork,
  onOpenOwnWork,
  androidAppGateway,
  onReinstallAndroidApp,
  translationGateway,
  deliveryGateway,
  onOpenTranslationSettings,
  onFindUpdateOnThisPc,
  onOpenExternal,
}: {
  gateway: LibraryGateway;
  androidAppGateway?: AndroidAppGateway;
  catalogGateway: CatalogDetailGateway;
  searchGateway?: Pick<SearchGateway, "search">;
  installs?: ScanInstallGateway;
  /** Adds work folders and archives into the install folder; absent where that can't be done. */
  addGateway?: LibraryAddGateway;
  /** Game translation, where the launcher can start games. */
  translationGateway?: TranslationGateway;
  /** Updates a game from the Archive, where downloads work. */
  deliveryGateway?: DeliveryGateway;
  /** The work whose Manage panel is open over the Library. */
  manage?: { installationId: string; tab?: ManageTab; field?: "start" };
  /** A work to show in the featured spot, such as one just added. */
  spotlight?: string;
  onManage: (installationId: string, tab?: ManageTab) => void | Promise<void>;
  onCloseManage?: () => void;
  onOpenMedia: (installationId: string) => void | Promise<void>;
  onOpenWork: (code: string) => void | Promise<void>;
  /** Opens the page of a work outside the catalog. */
  onOpenOwnWork?: (installationId: string) => void;
  onReinstallAndroidApp?: (workCode: string) => void | Promise<void>;
  onOpenTranslationSettings?: () => void;
  /** Opens the scan of the user's folder, to look for a game's newer archive. */
  onFindUpdateOnThisPc?: () => void;
  onOpenExternal?: (url: string) => Promise<void>;
}) {
  const { includeUnreviewed, locale, t } = usePresentation();
  const player = usePlaybackReader();
  const reader = useReader();
  const queryClient = useQueryClient();
  const [lens, setLens] = useState<LibraryLens>("all");
  const [view, setView] = useState<LibraryView>(readLibraryView);
  const [adding, setAdding] = useLibraryAdd(addGateway);
  const [addOpen, setAddOpen] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [confirmRemoveAndroidApp, setConfirmRemoveAndroidApp] = useState<string | null>(null);
  // A new object on every click, so choosing the same card again scrolls back to it.
  const [selection, setSelection] = useState<{ installationId: string } | null>(null);
  const featureRef = useRef<HTMLElement>(null);
  const previousActiveLaunches = useRef<Set<string>>(new Set());
  const shelves = useQuery({
    queryKey: ["library", "shelves"],
    queryFn: () => gateway.readShelves(),
  });
  const androidApps = useQuery({
    queryKey: ["library", "android-apps"],
    queryFn: () => androidAppGateway?.list() ?? Promise.resolve([]),
    enabled: androidAppGateway !== undefined,
    refetchInterval: androidAppGateway ? 15_000 : false,
  });
  const launches = useQuery({
    queryKey: ["library", "launches", "recent"],
    queryFn: () => gateway.listRecentLaunches(50),
    select: (activities) => activities.map(({ id, installationId, status }) => ({
      id,
      installationId,
      status,
    })),
    // Idle polling is the pill's job; here only a running launch is followed.
    refetchInterval: (query) => query.state.data?.some((activity) => launchActivityIsActive(activity.status))
      ? launchPollInterval(query.state.data, Boolean(gateway.subscribeLaunchActivity))
      : false,
  });
  const activeLaunchIds = (launches.data ?? []).flatMap((activity) => (
    launchActivityIsActive(activity.status) ? [activity.id] : []
  ));
  const activeLaunchKey = [...activeLaunchIds].sort().join("\0");

  useEffect(() => {
    const current = new Set(activeLaunchIds);
    const launchSettled = [...previousActiveLaunches.current].some((id) => !current.has(id));
    previousActiveLaunches.current = current;
    if (launchSettled) {
      void queryClient.invalidateQueries({ queryKey: ["library", "shelves"] });
    }
  }, [activeLaunchKey, queryClient]);
  const personalization = useQuery({
    queryKey: ["library", "personalization"],
    queryFn: () => gateway.readLocalPersonalization(),
  });
  const installations = shelves.data?.installations ?? [];
  const preparedInstallationIds = installations.flatMap((installation) => (
    installation.detection.packageInspection !== null ? [installation.id] : []
  ));
  const preparedPackages = useQuery({
    queryKey: ["library", "prepared-packages", preparedInstallationIds],
    queryFn: () => gateway.readPreparedPackages(preparedInstallationIds),
    enabled: preparedInstallationIds.length > 0,
    staleTime: 30_000,
  });
  const installationIds = installations.map((installation) => installation.id);
  const installationHealth = useQuery({
    queryKey: ["library", "installation-healths", installationIds],
    queryFn: () => gateway.readInstallationHealths(installationIds),
    enabled: installationIds.length > 0,
    staleTime: 30_000,
  });
  const androidAppViews = androidApps.data ?? [];
  const workCodes = [...new Set([
    ...installations.flatMap((installation) => {
    const code = effectiveIdentity(installation);
    return code ? [code] : [];
    }),
    ...androidAppViews.map((item) => item.association.workCode),
  ])];
  const catalogWorks = useQuery({
    queryKey: catalogKeys.works(workCodes),
    queryFn: () => catalogGateway.readWorks(workCodes),
    enabled: workCodes.length > 0,
    staleTime: 5 * 60_000,
  });
  const preparedByInstallation = new Map<string, PreparedPackageInstallation | null>(
    (preparedPackages.data ?? []).map((prepared) => [prepared.installationId, prepared]),
  );
  const workByCode = new Map<string, CatalogWork>(
    (catalogWorks.data ?? []).map((work) => [work.code, work]),
  );
  const healthByInstallation = new Map<string, InstallationHealthReport>(
    (installationHealth.data ?? []).map((report) => [report.installationId, report]),
  );
  const lastOpened = shelves.data ? lastOpenedByInstallation(shelves.data) : new Map<string, string>();
  const totalsByInstallation = launchTotalsByInstallation(shelves.data?.launchTotals ?? []);
  const libraryAddons = useLibraryAddons(gateway);
  const missingBaseCodes = [...new Set([...libraryAddons.values()].map(({ base }) => base.code))]
    .filter((code) => !workCodes.includes(code))
    .sort();
  const missingBases = useQuery({
    queryKey: catalogKeys.works(missingBaseCodes),
    queryFn: () => catalogGateway.readWorks(missingBaseCodes),
    enabled: missingBaseCodes.length > 0,
    staleTime: 5 * 60_000,
  });
  const addonTypes = new Map([...libraryAddons].map(([id, { base }]) => [id, base.relationType] as const));
  const addonsInGames = useAddonsInGames(gateway);
  const sizes = useWorkSizes(gateway);
  const collectionEntries: LibraryCollectionEntry[] = installations.map((installation) => {
    const code = effectiveIdentity(installation);
    const addon = libraryAddons.get(installation.id);
    const prepared = preparedByInstallation.get(installation.id);
    const action = addon
      ? addonPrimaryAction(installation)
      : installationPrimaryAction(installation, prepared);
    // An archive still to unpack is no work on the disk yet.
    const totals = prepared || installation.detection.packageInspection === null
      ? workTotals(installation, prepared ?? null, sizes)
      : null;
    return {
      installation,
      work: code ? workByCode.get(code) : undefined,
      action,
      opensFolder: Boolean(addon) && action === null && installation.status === "ready"
        && Boolean(gateway.openInstallationFolder),
      resume: shelves.data ? resumeForInstallation(shelves.data, installation.id) : null,
      latestLaunch: launches.data?.find((activity) => activity.installationId === installation.id) ?? null,
      launchTotals: totalsByInstallation.get(installation.id) ?? null,
      health: healthByInstallation.get(installation.id) ?? null,
      update: availableUpdate(installation, prepared, code ? workByCode.get(code)?.latestUpdate : null)?.newest ?? null,
      fileCount: totals?.files ?? prepared?.installedFileCount ?? installation.detection.contentItems.length,
      addonBase: addon?.base ?? null,
      inGame: Boolean(addon) && addonsInGames.has(installation.id),
      lastOpenedAt: lastOpened.get(installation.id) ?? null,
      sizeBytes: totals?.bytes ?? null,
    };
  });
  const entryByInstallation = new Map(collectionEntries.map((entry) => [
    entry.installation.id,
    entry,
  ]));
  for (const entry of collectionEntries) {
    const game = entry.opensFolder && entry.inGame
      ? entryByInstallation.get(addonsInGames.get(entry.installation.id)!)
      : undefined;
    if (game?.action === "launch_executable") entry.plays = game;
  }
  const visibleIds = new Set(collectionEntries.flatMap((entry) => (
    includeUnreviewed || entry.installation.status !== "needs_review" ? [entry.installation.id] : []
  )));
  const isVisible = (installationId: string) => visibleIds.has(installationId);
  const games = gamesOfAddons(collectionEntries, addonsInGames, isVisible);
  const kindByInstallation = filedKinds(
    collectionEntries,
    games,
    (code) => workByCode.get(code) ?? missingBases.data?.find((work) => work.code === code),
  );
  // The tabs count exactly what the list and the grid show under them.
  const topEntries = groupAddons(collectionEntries, games, isVisible);
  const kindOf = ({ installation }: LibraryCollectionEntry) => kindByInstallation.get(installation.id)!;
  const lensCounts = libraryLensCounts(topEntries.map(kindOf));
  const needsReviewLenses = new Set<LibraryLens>(collectionEntries.flatMap((entry) => (
    isVisible(entry.installation.id) && entry.installation.status === "needs_review" ? ["all", kindOf(entry)] : []
  )));
  const inLens = (installationId: string) => (
    isVisible(installationId) && matchesLibraryLens(lens, kindByInstallation.get(installationId)!)
  );
  const lensEntries = topEntries.filter((entry) => inLens(entry.installation.id));
  const lensInstallationIds = new Set(
    collectionEntries.flatMap((entry) => (inLens(entry.installation.id) ? [entry.installation.id] : [])),
  );
  const windowsOnlyWorks = useWindowsOnlyWorks(gateway, view === "list" ? collectionEntries.flatMap((entry) => (
    entry.action === "launch_executable" ? [entry.installation.id] : []
  )) : []);
  const featuredId = shelves.data
    ? featuredInstallationId(shelves.data, lensInstallationIds)
    : null;
  const selected = selection && inLens(selection.installationId)
    ? entryByInstallation.get(selection.installationId)
    : undefined;
  const featured = selected
    ?? (spotlight ? collectionEntries.find((entry) => entry.installation.id === spotlight) : undefined)
    ?? (featuredId ? entryByInstallation.get(featuredId) : undefined)
    ?? lensEntries[0]
    ?? null;
  const shown = useSteadyFeature(
    featured,
    entryByInstallation,
    gateway,
    preparedInstallationIds.length === 0 || preparedPackages.status !== "pending",
  );
  const shownFeature = shown.entry;
  // A work is counted once however often it is installed, and only where the page shows it.
  const countedId = ({ installation }: LibraryCollectionEntry) => (
    effectiveIdentity(installation)?.toLocaleLowerCase() ?? `installation:${installation.id}`
  );
  const countedEntries = collectionEntries.filter((entry) => isVisible(entry.installation.id));
  const installedAddons = new Set(countedEntries.filter((entry) => entry.addonBase).map(countedId));
  const installedWorks = new Set([
    ...countedEntries.filter((entry) => !entry.addonBase).map(countedId),
    ...androidAppViews.filter((item) => item.runtime.state !== "missing")
      .map((item) => item.association.workCode.toLocaleLowerCase()),
  ]);

  useEffect(() => {
    setSelection(null);
  }, [spotlight]);
  useEffect(() => {
    if (!selection) return;
    const reduceMotion = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
    featureRef.current?.scrollIntoView?.({ behavior: reduceMotion ? "auto" : "smooth", block: "nearest" });
  }, [selection]);
  const select = (installationId: string) => setSelection({ installationId });

  const refresh = async () => {
    if (refreshing) return;
    setRefreshing(true);
    try {
      await Promise.all([
        shelves.refetch(),
        androidApps.refetch(),
        launches.refetch(),
        personalization.refetch(),
        preparedPackages.refetch(),
        installationHealth.refetch(),
        catalogWorks.refetch(),
      ]);
    } finally {
      setRefreshing(false);
    }
  };
  const invalidateActivity = async () => {
    await Promise.all([
      queryClient.invalidateQueries({ queryKey: ["library", "launches"] }),
      queryClient.invalidateQueries({ queryKey: ["library", "shelves"] }),
    ]);
  };
  const stop = useMutation({
    mutationFn: (activityId: string) => gateway.stopLaunch(activityId),
    onSettled: invalidateActivity,
  });
  const resetPlayTime = useMutation({
    mutationFn: (installationId: string) => gateway.resetPlayTime!(installationId),
    onSettled: invalidateActivity,
  });
  const shownGames = useQuery({
    queryKey: shownGamesKey,
    queryFn: () => translationGateway!.shownGames!(),
    enabled: Boolean(translationGateway?.shownGames),
    staleTime: 5 * 60_000,
  });
  const launch = useMutation({
    mutationFn: (installationId: string) => gateway.launchInstallation(installationId),
    onSuccess: (activity) => {
      queryClient.setQueryData<LaunchActivity[]>(["library", "launches", "recent"], (current) => [
        activity,
        ...(current ?? []).filter((item) => item.id !== activity.id),
      ]);
    },
    onSettled: invalidateActivity,
  });
  const updateAndroidApp = (updated: AndroidAppView) => {
    queryClient.setQueryData<AndroidAppView[]>(["library", "android-apps"], (current) => (
      (current ?? []).map((item) => item.association.id === updated.association.id ? updated : item)
    ));
  };
  const launchAndroidApp = useMutation({
    mutationFn: (associationId: string) => {
      if (!androidAppGateway) throw new Error("Android app launch is unavailable");
      return androidAppGateway.launch(associationId);
    },
    onSuccess: updateAndroidApp,
  });
  const removeAndroidApp = useMutation({
    mutationFn: (associationId: string) => {
      if (!androidAppGateway) throw new Error("Android app association is unavailable");
      return androidAppGateway.remove(associationId);
    },
    onSuccess: (_, associationId) => {
      queryClient.setQueryData<AndroidAppView[]>(["library", "android-apps"], (current) => (
        (current ?? []).filter((item) => item.association.id !== associationId)
      ));
      setConfirmRemoveAndroidApp(null);
    },
  });
  const browse = gateway.openInstallationFolder
    ? (installationId: string) => {
      gateway.openInstallationFolder!(installationId).catch(() => void onManage(installationId, "files"));
    }
    : undefined;
  const activate = (
    entry: LibraryCollectionEntry,
    requestedAction: LaunchActionKind | null = entry.action,
  ) => {
    if (!requestedAction && entry.plays) {
      activate(entry.plays);
    } else if (!requestedAction && entry.opensFolder && browse) {
      browse(entry.installation.id);
    } else if (!requestedAction) {
      void onManage(entry.installation.id);
    } else if (requestedAction === "play_audio" || requestedAction === "play_video") {
      const kind = requestedAction === "play_audio" ? "audio" : "video";
      void playInChosenPlayer(gateway, entry.installation.id, kind, null).then((played) => {
        if (!played) void onOpenMedia(entry.installation.id);
      });
    } else if (isReaderAction(requestedAction)) {
      void reader.open(entry.installation.id);
    } else if (isMediaLaunchAction(requestedAction)) {
      void onOpenMedia(entry.installation.id);
    } else if (requestedAction === "launch_executable") {
      if (launch.isPending && launch.variables === entry.installation.id) return;
      if (entry.latestLaunch && launchActivityIsActive(entry.latestLaunch.status)) return;
      launch.mutate(entry.installation.id);
    } else {
      void onManage(entry.installation.id);
    }
  };
  const metadataErrors = [preparedPackages.error, catalogWorks.error];
  const blockedExecutableInstallations = new Set(collectionEntries.flatMap((entry) => (
    entry.action === "launch_executable"
      && entry.latestLaunch
      && launchActivityIsActive(entry.latestLaunch.status)
      ? [entry.installation.id]
      : []
  )));
  if (launch.isPending && launch.variables) {
    blockedExecutableInstallations.add(launch.variables);
  }

  return (
    <TranslatedWorksProvider gateway={translationGateway}>
    <OwnWorkDetailsProvider gateway={gateway} onOpenPage={onOpenOwnWork}>
      <main className="library-page">
        <LibraryHomeBar
          count={shelves.isPending || androidApps.isLoading ? null : installedWorks.size}
          addons={installedAddons.size}
          view={view}
          onView={(next) => {
            setView(next);
            writeLibraryView(next);
          }}
          refreshing={refreshing}
          onRefresh={() => { void refresh(); }}
        >
          {addGateway ? (
            <LibraryAddButton
              gateway={addGateway}
              installs={installs}
              view={adding}
              onView={setAdding}
              onOpen={() => setAddOpen(true)}
            />
          ) : null}
        </LibraryHomeBar>

        {shelves.isPending ? <LibraryLoading /> : null}
        <LibraryErrors
          errors={[
            shelves.error,
            launches.error,
            launch.error,
            personalization.error,
            androidApps.error,
            launchAndroidApp.error,
            removeAndroidApp.error,
            ...metadataErrors,
          ]}
        />

        {androidAppViews.length ? (
          <AndroidAppLibrary
            items={androidAppViews}
            workByCode={workByCode}
            launchingId={launchAndroidApp.isPending ? launchAndroidApp.variables ?? null : null}
            removingId={removeAndroidApp.isPending ? removeAndroidApp.variables ?? null : null}
            confirmRemoveId={confirmRemoveAndroidApp}
            onLaunch={(associationId) => launchAndroidApp.mutate(associationId)}
            onConfirmRemove={setConfirmRemoveAndroidApp}
            onRemove={(associationId) => removeAndroidApp.mutate(associationId)}
            onOpenWork={onOpenWork}
            onReinstall={onReinstallAndroidApp}
          />
        ) : null}

        <div className="library-home-body">
          {installations.length ? (
            <LibraryLensRail
              lens={lens}
              counts={lensCounts}
              needsReview={needsReviewLenses}
              onSelect={setLens}
            />
          ) : null}

          <div className="library-home-content" data-library-kind={lens}>
            {shownFeature ? (
              <LibraryFeature
                ref={featureRef}
                entry={shownFeature}
                gateway={gateway}
                preferEnglish={locale !== "ja-JP"}
                settling={shown.waiting}
                windowsOnly={shown.windowsOnly}
                launchingId={launch.isPending ? launch.variables ?? null : null}
                entryOf={(installationId) => entryByInstallation.get(installationId)}
                stopping={stop.isPending}
                english={Boolean(shownGames.data?.includes(shownFeature.installation.id))}
                resetting={resetPlayTime.isPending}
                onResetPlayTime={gateway.resetPlayTime
                  ? () => resetPlayTime.mutate(shownFeature.installation.id)
                  : undefined}
                onActivate={(played) => {
                  // The game played last is featured: an add-on's card that starts its base stays.
                  if (played !== shownFeature) select(shownFeature.installation.id);
                  activate(played);
                }}
                onStop={(installationId) => {
                  const active = launches.data?.find((activity) => (
                    activity.installationId === installationId && launchActivityIsActive(activity.status)
                  ));
                  if (active) stop.mutate(active.id);
                }}
                onManage={(tab) => void onManage(shownFeature.installation.id, tab)}
                onOpenWork={shownFeature.work
                  ? () => void onOpenWork(shownFeature.work!.code)
                  : onOpenOwnWork ? () => onOpenOwnWork(shownFeature.installation.id) : undefined}
                onBrowse={browse ? () => browse(shownFeature.installation.id) : undefined}
                addon={libraryAddons.get(shownFeature.installation.id) ?? null}
                onOpenEntry={(installationId) => {
                  if (!inLens(installationId)) setLens("all");
                  select(installationId);
                }}
                onOpenBase={(code) => void onOpenWork(code)}
                onShowBase={(code) => {
                  const base = installations.find((installation) => (
                    effectiveIdentity(installation)?.toLocaleLowerCase() === code.toLocaleLowerCase()
                  ));
                  if (!base) {
                    void onOpenWork(code);
                    return;
                  }
                  if (!inLens(base.id)) setLens("all");
                  select(base.id);
                }}
                deliveryGateway={deliveryGateway}
                installs={installs}
                onFindUpdateOnThisPc={onFindUpdateOnThisPc}
              />
            ) : null}

            {view === "list" ? (
              <LibraryList
                entries={lensEntries.map((entry) => (
                  windowsOnlyWorks.has(entry.installation.id) ? { ...entry, windowsOnly: true } : entry
                ))}
                activatingInstallationId={launch.isPending ? launch.variables ?? null : null}
                selectedId={featured?.installation.id ?? null}
                onSelect={select}
                onActivate={activate}
                onManage={onManage}
                onOpenWork={onOpenWork}
                onBrowse={browse}
              />
            ) : view === "grid" ? (
              <LibraryCollection
                entries={lensEntries}
                activatingInstallationId={launch.isPending ? launch.variables ?? null : null}
                selectedId={featured?.installation.id ?? null}
                onSelect={select}
                onActivate={activate}
                onManage={onManage}
                onOpenWork={onOpenWork}
                onBrowse={browse}
              />
            ) : (
              <>
                {shelves.data?.installations.length ? (
                  <LibraryShelves
                    shelves={shelves.data}
                    workByCode={workByCode}
                    preparedByInstallation={preparedByInstallation}
                    inLens={inLens}
                    blockedExecutableInstallations={blockedExecutableInstallations}
                    addonTypes={addonTypes}
                    addonsInGames={addonsInGames}
                    gamesOfAddons={games}
                    gamesPlayed={new Map(collectionEntries.flatMap(({ installation, addonBase, plays }) => (
                      plays && addonBase
                        ? [[installation.id, {
                          installationId: plays.installation.id,
                          title: addonBaseTitle(addonBase, locale !== "ja-JP"),
                        }] as const]
                        : []
                    )))}
                    selectedId={featured?.installation.id ?? null}
                    onSelect={select}
                    onActivate={(installationId, action) => {
                      const entry = entryByInstallation.get(installationId);
                      if (entry) activate(entry, action);
                    }}
                    onManage={(installationId, tab) => void onManage(installationId, tab)}
                    onOpenWork={onOpenWork}
                    onBrowse={browse}
                  />
                ) : null}

                {personalization.data && personalizationHasContent(personalization.data) ? (
                  <LibraryPersonalization
                    gateway={gateway}
                    personalization={personalization.data}
                    onOpenWork={onOpenWork}
                    onOpenVoiceQueue={() => { void player().openVoiceQueue(); }}
                  />
                ) : null}
              </>
            )}
          </div>
        </div>

        {shelves.data?.installations.length === 0 && androidAppViews.length === 0 ? (
          <section className="library-empty">
            <LibraryIcon aria-hidden="true" />
            <h2>{t("library.emptyTitle")}</h2>
            <p>{t("library.emptyHelp")}</p>
          </section>
        ) : null}

        {manage ? (
          <LibraryManageDrawer
            installationId={manage.installationId}
            initialTab={manage.tab}
            initialField={manage.field}
            gateway={gateway}
            catalogGateway={catalogGateway}
            searchGateway={searchGateway}
            installs={installs}
            translationGateway={translationGateway}
            onClose={() => onCloseManage?.()}
            onOpenWork={(code) => void onOpenWork(code)}
            onOpenTranslationSettings={onOpenTranslationSettings}
            onOpenExternal={onOpenExternal}
          />
        ) : null}
      </main>
      {addGateway && adding && addOpen ? (
        <LibraryAddSheet
          view={adding}
          gateway={addGateway}
          installs={installs}
          addons={gateway}
          catalogGateway={catalogGateway}
          searchGateway={searchGateway}
          onHide={() => setAddOpen(false)}
          onManage={(installationId) => {
            setAddOpen(false);
            void onManage(installationId, "general");
          }}
        />
      ) : null}
    </OwnWorkDetailsProvider>
    </TranslatedWorksProvider>
  );
}

function AndroidAppLibrary({
  items,
  workByCode,
  launchingId,
  removingId,
  confirmRemoveId,
  onLaunch,
  onConfirmRemove,
  onRemove,
  onOpenWork,
  onReinstall,
}: {
  items: AndroidAppView[];
  workByCode: Map<string, CatalogWork>;
  launchingId: string | null;
  removingId: string | null;
  confirmRemoveId: string | null;
  onLaunch: (associationId: string) => void;
  onConfirmRemove: (associationId: string | null) => void;
  onRemove: (associationId: string) => void;
  onOpenWork: (workCode: string) => void | Promise<void>;
  onReinstall?: (workCode: string) => void | Promise<void>;
}) {
  const { locale, t } = usePresentation();
  const preferEnglish = locale !== "ja-JP";
  return (
    <section className="library-android-apps" aria-labelledby="library-android-apps-title">
      <header>
        <span className="library-android-apps-mark"><Smartphone aria-hidden="true" /></span>
        <div>
          <h2 id="library-android-apps-title">{t("androidApp.libraryTitle")}</h2>
          <p>{t("androidApp.libraryHelp")}</p>
        </div>
        <strong>{items.length}</strong>
      </header>
      <ul>
        {items.map((item) => {
          const { association, runtime } = item;
          const work = workByCode.get(association.workCode);
          const title = work
            ? workTitle(work, preferEnglish)
            : association.workCode;
          const busy = launchingId === association.id || removingId === association.id;
          const confirming = confirmRemoveId === association.id;
          return (
            <li key={association.id} data-state={runtime.state}>
              <span className="library-android-app-state" aria-hidden="true">
                {runtime.state === "signer_mismatch"
                  ? <ShieldAlert />
                  : runtime.state === "missing"
                    ? <X />
                    : <Smartphone />}
              </span>
              <div className="library-android-app-copy">
                <small>{title}</small>
                <h3>{runtime.applicationLabel ?? association.applicationLabel}</h3>
                <p>
                  <span>{association.packageName}</span>
                  <span aria-hidden="true"> · </span>
                  <span>{t("androidPackage.version", {
                    version: runtime.versionName ?? runtime.versionCode
                      ?? association.associatedVersionName ?? association.associatedVersionCode,
                  })}</span>
                </p>
                <strong className={`library-android-app-status is-${runtime.state}`}>
                  {t(androidAppStateKey(runtime.state))}
                </strong>
                {runtime.technicalDetail ? (
                  <details>
                    <summary>{t("androidPackage.errorDetails")}</summary>
                    <p>{runtime.technicalDetail}</p>
                  </details>
                ) : null}
              </div>
              <div className="library-android-app-actions">
                <button type="button" disabled={busy} onClick={() => void onOpenWork(association.workCode)}>
                  {t("androidApp.viewWork")}
                </button>
                {runtime.state === "ready" ? (
                  <button
                    className="is-primary"
                    type="button"
                    disabled={busy}
                    onClick={() => onLaunch(association.id)}
                  >
                    {launchingId === association.id
                      ? <LoaderCircle className="app-spin" aria-hidden="true" />
                      : <Play aria-hidden="true" />}
                    {t(launchingId === association.id ? "androidApp.launching" : "androidApp.launch")}
                  </button>
                ) : onReinstall ? (
                  <button type="button" disabled={busy} onClick={() => void onReinstall(association.workCode)}>
                    <RefreshCw aria-hidden="true" />{t("androidApp.reinstall")}
                  </button>
                ) : null}
                {confirming ? (
                  <>
                    <button type="button" disabled={busy} onClick={() => onConfirmRemove(null)}>
                      {t("common.cancel")}
                    </button>
                    <button className="is-danger" type="button" disabled={busy} onClick={() => onRemove(association.id)}>
                      {removingId === association.id
                        ? <LoaderCircle className="app-spin" aria-hidden="true" />
                        : <Trash2 aria-hidden="true" />}
                      {t("androidApp.confirmRemove")}
                    </button>
                  </>
                ) : (
                  <button type="button" disabled={busy} onClick={() => onConfirmRemove(association.id)}>
                    <Trash2 aria-hidden="true" />{t("androidApp.remove")}
                  </button>
                )}
              </div>
            </li>
          );
        })}
      </ul>
      <p className="library-android-app-footnote">{t("androidApp.removeHelp")}</p>
    </section>
  );
}

function androidAppStateKey(state: AndroidAppRuntimeState) {
  switch (state) {
    case "ready": return "androidApp.state.ready" as const;
    case "not_launchable": return "androidApp.state.notLaunchable" as const;
    case "missing": return "androidApp.state.missing" as const;
    case "signer_mismatch": return "androidApp.state.signerMismatch" as const;
    case "unavailable": return "androidApp.state.unavailable" as const;
  }
}

function personalizationHasContent(
  personalization: LocalPersonalization,
): boolean {
  return personalization.favorites.length > 0
    || personalization.becauseYou.length > 0
    || personalization.voiceMix.length > 0;
}

const STEADY_FEATURE_WAIT_MS = 250;

/**
 * The entry the featured card draws, and whether its game runs only on
 * Windows. That answer comes after the card would be drawn: it can be asked
 * only once the entry's prepared package says Play starts a program
 * (`actionKnown`), and its chip and notice would then move the card's centred
 * text. So a new entry waits for both, at most a quarter second: the entry
 * before stays on screen meanwhile, and a first card draws its text hidden.
 * An answer already in the cache is used at once. The card reads the answer
 * from here, so a page show reads it once.
 */
function useSteadyFeature(
  next: LibraryCollectionEntry | null,
  entries: Map<string, LibraryCollectionEntry>,
  gateway: LibraryGateway,
  actionKnown: boolean,
): { entry: LibraryCollectionEntry | null; waiting: boolean; windowsOnly: boolean } {
  const queryClient = useQueryClient();
  const nextId = next?.installation.id ?? null;
  const answer = useWindowsOnly(gateway, next?.action === "launch_executable" ? nextId : null);
  const [shownId, setShownId] = useState<string | null>(null);
  const [waitedOut, setWaitedOut] = useState<string | null>(null);
  const ready = (actionKnown && answer.settled) || waitedOut === nextId;
  useEffect(() => {
    if (ready) return undefined;
    const timer = window.setTimeout(() => setWaitedOut(nextId), STEADY_FEATURE_WAIT_MS);
    return () => window.clearTimeout(timer);
  }, [ready, nextId]);
  useEffect(() => {
    if (ready) setShownId(nextId);
  }, [ready, nextId]);
  if (ready) return { entry: next, waiting: false, windowsOnly: answer.windowsOnly };
  const before = shownId === null ? undefined : entries.get(shownId);
  return before
    ? {
      entry: before,
      waiting: false,
      windowsOnly: queryClient.getQueryData(windowsOnlyKey(before.installation.id)) === true,
    }
    : { entry: next, waiting: true, windowsOnly: false };
}

function LibraryFeature({
  ref,
  entry,
  gateway,
  preferEnglish,
  settling = false,
  windowsOnly: ownWindowsOnly = false,
  launchingId,
  entryOf,
  stopping,
  english,
  resetting,
  onActivate: activate,
  onStop,
  onResetPlayTime,
  onManage,
  onOpenWork,
  onBrowse,
  addon,
  onOpenEntry,
  onOpenBase,
  onShowBase,
  deliveryGateway,
  installs,
  onFindUpdateOnThisPc,
}: {
  ref?: Ref<HTMLElement>;
  entry: LibraryCollectionEntry;
  gateway: LibraryGateway;
  /** The work is an add-on: what it needs, and the notice in place of Play (ADR 0106). */
  addon: LibraryAddon | null;
  /** Shows another Library entry here, such as an installed add-on of this work. */
  onOpenEntry: (installationId: string) => void;
  onOpenBase: (workCode: string) => void;
  /** Brings the base of an add-on here when the Library has it, else opens the base's page. */
  onShowBase: (workCode: string) => void;
  /** Updates a game from the Archive, where downloads work. */
  deliveryGateway?: DeliveryGateway;
  /** Updates a game from an archive on this computer. */
  installs?: ScanInstallGateway;
  onFindUpdateOnThisPc?: () => void;
  preferEnglish: boolean;
  /** Its text waits, hidden, for answers that would move it. */
  settling?: boolean;
  /** The game runs only on Windows: a chip, and a notice by Play. */
  windowsOnly?: boolean;
  /** The entry whose game is being started. */
  launchingId: string | null;
  /** Another entry of the Library, for an add-on whose card plays its base. */
  entryOf: (installationId: string) => LibraryCollectionEntry | undefined;
  /** Stopping the running game. */
  stopping: boolean;
  /** The game's translation is on and shown. */
  english: boolean;
  resetting: boolean;
  onResetPlayTime?: () => void;
  onActivate: (entry: LibraryCollectionEntry) => void;
  onStop: (installationId: string) => void;
  onManage: (tab: ManageTab) => void;
  onOpenWork?: () => void;
  onBrowse?: () => void;
}) {
  const { locale, setShowPlayTime, showPlayTime, t } = usePresentation();
  const player = usePlaybackReader();
  const [confirmReset, setConfirmReset] = useState(false);
  const onActivate = () => activate(entry);
  const playbackFor = async (
    installationId: string,
    ordinal: number,
    positionSeconds = 0,
  ) => {
    const playback = player();
    if (
      (entry.action === "play_video" || entry.action === "play_audio")
      && await playInChosenPlayer(gateway, installationId, entry.action === "play_audio" ? "audio" : "video", ordinal)
    ) {
      return;
    }
    if (playback.session?.installationId === installationId) {
      playback.selectOrdinal(ordinal, positionSeconds);
      return;
    }
    const opened = await playback.openWork(installationId);
    if (opened) playback.selectOrdinal(ordinal, positionSeconds);
  };
  const { installation, work, action, resume } = entry;
  // Never part of the card's wait: the notice and chip come when the read is in.
  const fix = useGameFix(gateway, action === "launch_executable" ? installation.id : null);
  const addons = useWorkAddons(gateway, effectiveIdentity(installation));
  const hasReadme = useInstallationReadme(gateway, addon ? installation.id : null);
  const addonGame = useAddonGame(gateway, {
    addon: addon ? installation.id : null,
    game: !addon && action === "launch_executable" ? installation.id : null,
  });
  const inGame = addonGame.view;
  // An add-on in its game plays that game, as the game's own Play does.
  const base = entry.opensFolder && inGame?.state === "in_game" && inGame.baseInstallationId
    ? entryOf(inGame.baseInstallationId)
    : undefined;
  const played = base ?? entry;
  const running = played.latestLaunch !== null && launchActivityIsActive(played.latestLaunch.status);
  const busy = launchingId === played.installation.id;
  const baseWindowsOnly = useWindowsOnly(gateway, base?.action === "launch_executable" ? base.installation.id : null);
  const windowsOnly = ownWindowsOnly || baseWindowsOnly.windowsOnly;
  const changing = addonGame.working !== null;
  const [removing, setRemoving] = useState<string | null>(null);
  const openReadme = gateway.openInstallationReadme
    ? () => void gateway.openInstallationReadme!(installation.id).catch(() => onBrowse?.())
    : undefined;
  const fixApplied = Boolean(fix.view?.applied) && !fix.view?.unfinished;
  const own = useOwnWork();
  const details = own.details(installation.id);
  const title = libraryDisplayTitle(installation, work, preferEnglish);
  const baseTitle = addon ? addonBaseTitle(addon.base, preferEnglish) : title;
  const addonMenu = [
    ...(addon && inGame && entry.opensFolder && (inGame.state === "ready" || inGame.state === "in_game") ? [
      { label: t("addon.place.addonFolder"), onSelect: () => addonGame.openFolder("addon") },
      { label: t("addon.place.gameFolder"), onSelect: () => addonGame.openFolder("game") },
    ] : []),
    // Its main button starts the program the player chose for it.
    ...(inGame?.state === "ready" && !entry.opensFolder ? [
      { label: t("addon.game.install"), onSelect: () => addonGame.install(installation.id) },
    ] : []),
    ...(inGame?.operationId && (inGame.state === "in_game" || !entry.opensFolder) ? [
      { label: t("addon.game.remove"), onSelect: () => setRemoving(inGame.operationId), danger: true },
    ] : []),
    // The Library no longer has these, so only the game's own card can take them out.
    ...addonGame.gameAddons.filter((item) => item.state === "in_game" && item.addonInstallationId === null).map((item) => ({
      label: t("addon.game.removeNamed", { addon: namedWorkTitle(item.work, preferEnglish) }),
      onSelect: () => setRemoving(item.operationId),
      danger: true,
    })),
  ];
  const inBase = inGame?.state === "already_in"
    || (inGame ? addonIsIn(inGame) : false)
    || (inGame?.place?.state === "placed" && inGame.place.alreadyIn);
  const heldAddons = new Set(addonGame.gameAddons.flatMap((item) => (
    item.state === "in_game" && item.addonInstallationId ? [item.addonInstallationId] : []
  )));
  const creator = libraryDisplayCreator(work, preferEnglish, details);
  const code = libraryDisplayCode(installation, details);
  const releaseDate = libraryReleaseDate(work, details);
  const kind = libraryContentKind(installation, action);
  const actionLabel = resume
    ? t("library.home.resume")
    : action && isMediaLaunchAction(action)
      ? t(mediaActionMessageKey(action))
      : action === "launch_executable"
        ? t("detail.play")
        : t("library.setUp");
  const featureItems = useFeatureItems(gateway, installation.id, action);
  useEffect(() => {
    setConfirmReset(false);
    setRemoving(null);
  }, [installation.id]);

  const menu = (
    <LibraryWorkMenu
      className="library-feature-menu"
      title={title}
      onOpenWork={onOpenWork}
      ownWork={!work}
      onManage={onManage}
      onBrowse={addon && addonMenu.length && entry.opensFolder ? undefined : onBrowse}
      playTime={entry.launchTotals ? {
        shown: showPlayTime,
        onShow: setShowPlayTime,
        onReset: onResetPlayTime ? () => setConfirmReset(true) : undefined,
      } : undefined}
      onRemoveFix={fixApplied && !fix.working ? fix.undo : undefined}
      addon={addonMenu}
      disabled={changing}
    />
  );

  return (
    <section ref={ref} className="library-feature" aria-label={t("library.home.featured")}>
      <div className="library-feature-backdrop" aria-hidden="true" key={installation.id}>
        <LibraryArtwork kind={kind} title={title} work={work} cover={own.coverUrl(installation.id)} />
      </div>
      <div className="library-feature-stage">
        <div className="library-feature-art cover-hover-frame">
          <LibraryArtwork kind={kind} title={title} work={work} cover={own.coverUrl(installation.id)} />
          <span className="library-feature-art-shade" aria-hidden="true" />
          <LibraryCoverFlags kind={kind} code={effectiveIdentity(installation)} addonType={addon?.base.relationType} />
        </div>
        <div className="library-feature-copy" data-settling={settling ? "" : undefined} aria-busy={settling || undefined}>
          {running ? (
            <span className="library-feature-kicker">
              <Gamepad2 aria-hidden="true" />
              {t("library.launchStatus.running")}<AnimatedDots />
            </span>
          ) : resume ? (
            <span className="library-feature-kicker">
              <Play fill="currentColor" aria-hidden="true" />
              {t("library.home.continue")}
            </span>
          ) : null}
          <h2 data-size={featureTitleSize(title)} title={title}>{title}</h2>
          {creator ? <p>{creator}</p> : null}
          {addon ? <AddonForLine base={addon.base} inGame={inBase} onOpen={onShowBase} /> : null}
          <div className="library-feature-meta">
            {work?.categories.map((category) => (
              <span key={category.code}>
                {localizedName(category.name, category.nameEnglish, preferEnglish)}
              </span>
            ))}
            {kind === "apps" ? null : (
              <span>
                {pluralText(t, locale, entry.fileCount, "library.home.filesOne", "library.home.files")}
              </span>
            )}
            {releaseDate ? <span>{releaseDate.slice(0, 4)}</span> : null}
            {english ? (
              <span>
                <Languages aria-hidden="true" />
                {t("library.home.english")}
              </span>
            ) : null}
            {code ? <span className="library-feature-code"><code>{code}</code></span> : null}
            {windowsOnly ? <span className="library-feature-windows-only">{t("runtime.windowsOnly.chip")}</span> : null}
            {fixApplied ? (
              <span className="library-feature-fix">
                <Wrench aria-hidden="true" />
                {t("library.fix.applied")}
              </span>
            ) : null}
          </div>
          <LibraryFeatureUpNext
            items={featureItems.data ?? []}
            enabled={action === "play_audio"}
            onPlay={(ordinal) => void playbackFor(installation.id, ordinal).then(onActivate)}
          />
        </div>
      </div>
      <div className="library-feature-dock" data-settling={settling ? "" : undefined}>
        <LibraryFeatureResume
          gateway={gateway}
          installationId={installation.id}
          action={action}
          resume={resume}
          playFrom={playbackFor}
          onActivate={onActivate}
        />
        <div className="library-feature-bar">
          <div className="library-feature-actions">
            {entry.opensFolder && !base && !running ? (
              inGame && inGame.state !== "by_hand" && inGame.state !== "already_in" ? (
                <AddonGameButton
                  view={inGame}
                  working={addonGame.working}
                  base={baseTitle}
                  onInstall={() => addonGame.install(installation.id)}
                  onRemove={() => setRemoving(inGame.operationId)}
                />
              ) : (
                <AddonFolderButtons
                  place={inGame?.state === "already_in"
                    ? { alreadyIn: true }
                    : inGame?.place?.state === "placed" ? inGame.place : null}
                  onOpenPlace={addonGame.openFolder}
                  onOpenFolder={onBrowse}
                />
              )
            ) : base && changing ? (
              <AddonGameButton
                view={inGame!}
                working={addonGame.working}
                base={baseTitle}
                onInstall={() => undefined}
                onRemove={() => undefined}
              />
            ) : (
              <button
                className={`library-feature-primary${base ? " addon-game-button" : ""}${running ? " is-running" : ""}`}
                type="button"
                disabled={busy || stopping || changing}
                onClick={running ? () => onStop(played.installation.id) : () => activate(played)}
              >
                {running
                  ? <Square fill="currentColor" aria-hidden="true" />
                  : played.action ? <Play fill="currentColor" aria-hidden="true" /> : <ListChecks aria-hidden="true" />}
                {busy
                  ? t("detail.launching")
                  : running
                    ? t("library.stopLaunch")
                    : base ? <BaseButtonLabel messageKey="addon.game.play" base={baseTitle} /> : actionLabel}
              </button>
            )}
            {entry.opensFolder && hasReadme && openReadme ? (
              <div className="addon-actions-rest">
                <AddonReadmeButton disabled={changing} onOpen={openReadme} />
                {menu}
              </div>
            ) : menu}
            {showPlayTime && entry.launchTotals ? <LibraryPlayed totals={entry.launchTotals} /> : null}
          </div>
          <InstalledAddonsRow
            key={installation.id}
            addons={addons.installedAddons}
            inGame={heldAddons}
            onOpen={onOpenEntry}
          />
        </div>
        <div className="library-feature-notes">
          {windowsOnly ? <WindowsOnlyMessage /> : null}
          {confirmReset && entry.launchTotals && onResetPlayTime ? (
            <div
              className="library-feature-confirm"
              role="alertdialog"
              aria-modal="false"
              aria-label={t("library.playTime.resetConfirm")}
            >
              <span>{t("library.playTime.resetConfirm")}</span>
              <button className="app-button is-solid-danger" type="button" disabled={resetting} onClick={onResetPlayTime}>
                {resetting ? <LoaderCircle className="app-spin" aria-hidden="true" /> : null}
                {t("library.playTime.reset")}
              </button>
              <button className="library-manage-link" type="button" disabled={resetting} onClick={() => setConfirmReset(false)}>
                {t("common.cancel")}
              </button>
            </div>
          ) : null}
          {work && entry.update && !changing ? (
            <GameUpdateNotice
              installationId={entry.installation.id}
              workCode={work.code}
              workTitle={title}
              latest={work.latestUpdate}
              showsProgress
              gateway={gateway}
              deliveryGateway={deliveryGateway}
              installs={installs}
              onFindOnThisPc={onFindUpdateOnThisPc}
            />
          ) : null}
          {changing ? null : <GameFixNotice fix={fix} />}
          {addon && inGame && (inGame.state !== "by_hand" || inGame.place?.state === "placed") ? (
            <AddonGameLine view={inGame} base={addon.base} onOpenBase={onOpenBase} />
          ) : addon ? <AddonNotice base={addon.base} hasReadme={hasReadme} onOpenBase={onOpenBase} /> : null}
          <AddonGameNotices
            game={addonGame}
            base={baseTitle}
            installed={addons.installedAddons}
            onInstall={(id) => addonGame.install(id)}
            onRemove={(item) => setRemoving(item.operationId)}
          />
        </div>
        {removing !== null ? (
          <AddonGameQuestion
            kind="remove"
            base={baseTitle}
            onConfirm={() => {
              setRemoving(null);
              addonGame.remove(removing);
            }}
            onCancel={() => setRemoving(null)}
          />
        ) : addonGame.asksAnyway !== null ? (
          <AddonGameQuestion
            kind="anyway"
            base={baseTitle}
            onConfirm={() => addonGame.install(addonGame.asksAnyway!, true)}
            onCancel={addonGame.dismiss}
          />
        ) : null}
      </div>
    </section>
  );
}

function useFeatureItems(gateway: LibraryGateway, installationId: string, action: LibraryCollectionEntry["action"]) {
  return useQuery({
    queryKey: ["library", "media", "items", installationId],
    queryFn: () => gateway.listMediaItems(installationId),
    enabled: action === "play_audio",
    staleTime: 5 * 60_000,
  });
}

/** Where the featured work stands: the player's time while it plays, else its saved place. */
function LibraryFeatureResume({
  gateway,
  installationId,
  action,
  resume,
  playFrom,
  onActivate,
}: {
  gateway: LibraryGateway;
  installationId: string;
  action: LibraryCollectionEntry["action"];
  resume: LibraryCollectionEntry["resume"];
  playFrom: (installationId: string, ordinal: number, positionSeconds: number) => Promise<void>;
  onActivate: () => void;
}) {
  const { t } = usePresentation();
  const player = usePlaybackReader();
  const playback = usePlaybackPart((value) => (value.session?.installationId === installationId ? value : null));
  const [seekPreview, setSeekPreview] = useState<number | null>(null);
  const { data: items } = useFeatureItems(gateway, installationId, action);
  const resumeOrdinal = playback?.item
    ? playback.item.ordinal
    : resume
      ? items?.find((item) => item.relativePath === resume.relativePath)?.ordinal
      : items?.[0]?.ordinal;
  // The place was saved in a file the work no longer plays. Opening the work
  // moves it to the version that plays, or starts at the first track.
  const placeLeftList = Boolean(resume && items && resumeOrdinal === undefined);
  const timelineDuration = playback
    ? playback.durationSeconds
    : resume?.durationMs ? resume.durationMs / 1_000 : null;
  const timelinePosition = seekPreview ?? (playback
    ? playback.positionSeconds
    : resume?.positionMs ? resume.positionMs / 1_000 : 0);
  const progress = timelineDuration && timelineDuration > 0
    ? Math.round(Math.max(0, Math.min(100, (timelinePosition / timelineDuration) * 100)))
    : null;

  useEffect(() => setSeekPreview(null), [installationId, resumeOrdinal]);

  const playFromMovedPlace = async (positionSeconds: number) => {
    const now = player();
    if (await playInChosenPlayer(gateway, installationId, "audio", null)) return;
    const place = (await now.openWork(installationId))?.progress;
    if (place && (place.itemOrdinal > 0 || place.positionMs > 0)) {
      now.selectOrdinal(place.itemOrdinal, positionSeconds);
    }
  };

  // A seek on the card starts the player at that point and opens it.
  const commitSeek = (positionSeconds: number) => {
    setSeekPreview(null);
    if (playback) playback.seek(positionSeconds);
    else if (resumeOrdinal !== undefined) {
      void playFrom(installationId, resumeOrdinal, positionSeconds).then(onActivate);
    } else if (placeLeftList) {
      void playFromMovedPlace(positionSeconds).then(onActivate);
    }
  };

  if (!resume && !playback) return null;
  return (
    <div className="library-feature-resume">
      <span>{playback?.item
        ? resumePlaceLabel(action, playback.item.relativePath, 0, null, t)
        : resume
          ? resumePlaceLabel(resume.action, resume.relativePath, resume.positionMs, resume.durationMs, t)
          : null}</span>
      {progress !== null && timelineDuration ? (
        <input
          className="library-feature-progress"
          type="range"
          min={0}
          max={timelineDuration}
          step={0.1}
          value={timelinePosition}
          aria-label={t("media.seek")}
          aria-valuetext={t("library.shelf.progress", { percent: progress })}
          style={{ "--library-progress": `${progress}%` } as CSSProperties}
          onChange={(event) => setSeekPreview(Number(event.currentTarget.value))}
          onPointerUp={(event) => commitSeek(Number(event.currentTarget.value))}
          onPointerCancel={() => setSeekPreview(null)}
          onKeyUp={(event) => {
            if (["ArrowLeft", "ArrowRight", "ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) {
              commitSeek(Number(event.currentTarget.value));
            }
          }}
          onBlur={(event) => {
            if (seekPreview !== null) commitSeek(Number(event.currentTarget.value));
          }}
        />
      ) : null}
    </div>
  );
}

function LibraryErrors({ errors }: { errors: Array<unknown> }) {
  const { t } = usePresentation();
  return errors.flatMap((error, index) => error ? [(
    <div className="app-callout" role="alert" key={`${String(error)}:${index}`}>
      <AlertTriangle aria-hidden="true" />
      {requestFailedText(t, error)}
    </div>
  )] : []);
}

function LibraryLoading() {
  const { t } = usePresentation();
  return <div className="library-loading"><LoaderCircle className="app-spin" aria-hidden="true" />{t("library.loading")}</div>;
}


function LibraryFeatureUpNext({
  items,
  enabled,
  onPlay,
}: {
  items: MediaSessionItem[];
  enabled: boolean;
  onPlay: (ordinal: number) => void;
}) {
  const { t } = usePresentation();
  if (!enabled || !items.length) return null;

  return (
    <div className="library-feature-upnext">
      <h3>{t("library.home.upNext")}</h3>
      <ol>
        {items.slice(0, 4).map((item, index) => (
          <li key={item.ordinal}>
            <button type="button" onClick={() => onPlay(item.ordinal)}>
              <span>{String(index + 1).padStart(2, "0")}</span>
              <strong title={mediaItemName(item)}>{mediaItemName(item)}</strong>
            </button>
          </li>
        ))}
      </ol>
    </div>
  );
}

/** Plays the work's videos or tracks in the player chosen for them, if one is; false otherwise. */
async function playInChosenPlayer(
  gateway: LibraryGateway,
  installationId: string,
  kind: MediaPlayerKind,
  ordinal: number | null,
): Promise<boolean> {
  if (!gateway.readLaunchOptions || !gateway.playInPlayer) return false;
  const options = await gateway.readLaunchOptions(installationId);
  if (!(kind === "audio" ? options.audioPlayer : options.videoPlayer)) return false;
  await gateway.playInPlayer(installationId, kind, ordinal);
  return true;
}
