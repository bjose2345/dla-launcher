import {
  AppShell,
  type AppShellNavItem,
  type ReadOnlyDeepLinkTarget,
  withCoverTransition,
} from "@dla-launcher/shared-ui/app";
import {
  CatalogPage,
  catalogRouteSearch,
  defaultCatalogRouteState,
  parseCatalogSearch,
} from "@dla-launcher/shared-ui/catalog";
import { DeliveryActivity } from "@dla-launcher/shared-ui/delivery/shell";
import {
  ActiveLaunchPill,
  CloseLauncherDialog,
  MediaDock,
  ReaderOverlay,
  manageTabs,
  useLibraryAddRefresh,
  type ManageTab,
  type MiniPlayerPlayerPage,
} from "@dla-launcher/shared-ui/library/shell";
import {
  LauncherUpdateNotice,
  launcherUpdateWaits,
  parseSettingsSearch,
  useLauncherUpdate,
  usePresentation,
} from "@dla-launcher/shared-ui/preferences/shell";
import { ScanInstallActivity, useLookForNewWorks } from "@dla-launcher/shared-ui/scanner/shell";
import { SupportRecoveryNotice } from "@dla-launcher/shared-ui/support/shell";
import { lazy, Suspense, useCallback, type ReactNode } from "react";
import {
  createRootRoute,
  createRoute,
  createRouter,
  redirect,
  useMatch,
  useNavigate,
} from "@tanstack/react-router";
import { openUrl } from "@tauri-apps/plugin-opener";

import { tauriCatalogGateway } from "./gateways/tauriCatalogGateway";
import {
  tauriAndroidAppGateway,
  tauriAndroidPackageGateway,
} from "./gateways/tauriAndroidPackageGateway";
import { tauriCoverCacheGateway } from "./gateways/tauriCoverCacheGateway";
import { tauriDeliveryGateway } from "./gateways/tauriDeliveryGateway";
import { tauriCatalogImportGateway } from "./gateways/tauriCatalogImportGateway";
import { tauriSearchGateway } from "./gateways/tauriSearchGateway";
import { tauriScannerGateway } from "./gateways/tauriScannerGateway";
import { tauriLibraryAddGateway } from "./gateways/tauriLibraryAddGateway";
import { tauriLauncherUpdateGateway } from "./gateways/tauriLauncherUpdateGateway";
import { tauriFileNameGateway, tauriLibraryGateway } from "./gateways/tauriLibraryGateway";
import { tauriSupportGateway } from "./gateways/tauriSupportGateway";
import { tauriSystemGateway } from "./gateways/tauriSystemGateway";
import { tauriTranslationGateway } from "./gateways/tauriTranslationGateway";
import { includedSoftware, includedSoftwareOnLinux } from "./includedSoftware";

// The catalog is the default route and stays in the startup chunk; every other
// page loads when it is first opened.
const WorkDetailPage = lazy(() =>
  import("@dla-launcher/shared-ui/catalog/detail").then((module) => ({ default: module.WorkDetailPage })),
);
const AboutPage = lazy(() =>
  import("@dla-launcher/shared-ui/about").then((module) => ({ default: module.AboutPage })),
);
const AndroidPackagePage = lazy(() =>
  import("@dla-launcher/shared-ui/android-package").then((module) => ({ default: module.AndroidPackagePage })),
);
const CatalogImportPage = lazy(() =>
  import("@dla-launcher/shared-ui/importer").then((module) => ({ default: module.CatalogImportPage })),
);
const DownloadsPage = lazy(() =>
  import("@dla-launcher/shared-ui/delivery").then((module) => ({ default: module.DownloadsPage })),
);
const LibraryPage = lazy(() =>
  import("@dla-launcher/shared-ui/library/page").then((module) => ({ default: module.LibraryPage })),
);
const MediaSessionPage = lazy(() =>
  import("@dla-launcher/shared-ui/library/media").then((module) => ({ default: module.MediaSessionPage })),
);
const OwnWorkPage = lazy(() =>
  import("@dla-launcher/shared-ui/library/own-work").then((module) => ({ default: module.OwnWorkPage })),
);
const ScannerPage = lazy(() =>
  import("@dla-launcher/shared-ui/scanner").then((module) => ({ default: module.ScannerPage })),
);
const SettingsPage = lazy(() =>
  import("@dla-launcher/shared-ui/preferences").then((module) => ({ default: module.SettingsPage })),
);
const SupportPage = lazy(() =>
  import("@dla-launcher/shared-ui/support").then((module) => ({ default: module.SupportPage })),
);

const rootRoute = createRootRoute({
  component: RootRoute,
});

const catalogRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/",
  validateSearch: parseCatalogSearch,
  component: CatalogRoute,
});

const aboutRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/about",
  component: AboutRoute,
});

// The list follows the package the build is for; a build outside the Tauri
// CLI names no platform and gets what every desktop package has.
const packagedSoftware =
  __DLA_TARGET_PLATFORM__ === "android"
    ? []
    : __DLA_TARGET_PLATFORM__ === "linux"
      ? [...includedSoftware, ...includedSoftwareOnLinux]
      : includedSoftware;

function AboutRoute() {
  return (
    <LazyRoute>
      <AboutPage
        systemGateway={tauriSystemGateway}
        windowGateway={tauriSystemGateway}
        licenseGateway={tauriSystemGateway}
        onOpenProject={() => tauriSupportGateway.openProject()}
        version={`v${__DLA_LAUNCHER_VERSION__}`}
        includedSoftware={packagedSoftware}
      />
    </LazyRoute>
  );
}

const settingsRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/settings",
  validateSearch: parseSettingsSearch,
  beforeLoad: ({ search }) => {
    if (search.legacyAbout) throw redirect({ to: "/about", replace: true });
  },
  component: SettingsRoute,
});

function SettingsRoute() {
  const { tab } = settingsRoute.useSearch();
  const navigate = settingsRoute.useNavigate();
  return (
    <LazyRoute>
      <SettingsPage
        workPreferenceGateway={tauriLibraryGateway}
        coverCacheGateway={tauriCoverCacheGateway}
        fileNameGateway={tauriFileNameGateway}
        scannerRootGateway={tauriScannerGateway}
        windowGateway={tauriSystemGateway}
        translationGateway={translationGateway}
        closeQuestion={__DLA_TARGET_PLATFORM__ !== "android"}
        lookForNewWorks={__DLA_TARGET_PLATFORM__ !== "android"}
        updateGateway={launcherUpdateGateway}
        deliveryGateway={deliveryGateway}
        tab={tab}
        onOpenWork={(code) => navigate({ to: "/works/$code", params: { code } })}
        onTabChange={(next) => navigate({ search: { tab: next } })}
      />
    </LazyRoute>
  );
}

const supportRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/support",
  component: () => (
    <LazyRoute>
      <SupportPage gateway={tauriSupportGateway} />
    </LazyRoute>
  ),
});

const scannerRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/scanner",
  validateSearch: (search: Record<string, unknown>): { scan?: "start" } => ({
    scan: search.scan === "start" ? "start" as const : undefined,
  }),
  component: ScannerRoute,
});

const libraryRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/library",
  validateSearch: (search: Record<string, unknown>): { show?: string } => ({
    show: typeof search.show === "string" && search.show.length <= 512 ? search.show : undefined,
  }),
  component: LibraryRoute,
});

const libraryManageRoute = createRoute({
  getParentRoute: () => libraryRoute,
  path: "$installationId",
  validateSearch: (search: Record<string, unknown>): { intent?: "install"; tab?: ManageTab; field?: "start" } => ({
    intent: search.intent === "install" ? "install" as const : undefined,
    tab: manageTabs.find((tab) => tab === search.tab),
    field: search.field === "start" ? "start" as const : undefined,
  }),
});

const libraryMediaRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/library/$installationId/media",
  component: LibraryMediaRoute,
});

const ownWorkRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/library/$installationId/work",
  component: OwnWorkRoute,
});

const importRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/import",
  component: ImportRoute,
});

const androidPackageRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/android-packages",
  validateSearch: (search: Record<string, unknown>) => ({
    work: typeof search.work === "string" && search.work.length > 0 && search.work.length <= 64
      ? search.work
      : undefined,
  }),
  component: AndroidPackageRoute,
});

// Install from DLA is offered on the desktop builds only.
const deliveryGateway = __DLA_TARGET_PLATFORM__ === "android" ? undefined : tauriDeliveryGateway;
// Games are started, and so translated, on desktop only.
const translationGateway = __DLA_TARGET_PLATFORM__ === "android" ? undefined : tauriTranslationGateway;
// The launcher updates itself on desktop only, and only where it was installed
// by its own installer; the view says whether this copy is one.
const launcherUpdateGateway = __DLA_TARGET_PLATFORM__ === "android" ? undefined : tauriLauncherUpdateGateway;

const downloadsRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/downloads",
  component: DownloadsRoute,
});

function DownloadsRoute() {
  const navigate = useNavigate();
  return (
    <LazyRoute>
      <DownloadsPage
        gateway={tauriDeliveryGateway}
        catalogGateway={tauriCatalogGateway}
        onOpenWork={(code) => withCoverTransition(() => navigate({ to: "/works/$code", params: { code } }))}
        onOpenInstallation={(installationId) => navigate({ to: "/library", search: { show: installationId } })}
        onOpenCatalog={() => navigate({ to: "/", search: catalogRouteSearch(defaultCatalogRouteState) })}
        onOpenSettings={() => navigate({ to: "/settings", search: { tab: "library" } })}
        onOpenExternal={openUrl}
      />
    </LazyRoute>
  );
}

const workRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/works/$code",
  component: WorkRoute,
});

const routeTree = rootRoute.addChildren([
  catalogRoute,
  scannerRoute,
  libraryRoute.addChildren([libraryManageRoute]),
  libraryMediaRoute,
  ownWorkRoute,
  importRoute,
  androidPackageRoute,
  ...(deliveryGateway ? [downloadsRoute] : []),
  settingsRoute,
  supportRoute,
  aboutRoute,
  workRoute,
]);

export const router = createRouter({ routeTree });

/** The audio player's page of a work, where the mini player's restore goes. */
export const audioPlayerPage: MiniPlayerPlayerPage = {
  shows: (installationId) => Boolean(router.matchRoute(
    { to: "/library/$installationId/media", params: { installationId } },
    { includeSearch: false },
  )),
  open: (installationId) => void router.navigate({
    to: "/library/$installationId/media",
    params: { installationId },
  }),
};

let readOnlyDeepLinkNavigationPending = false;

export async function navigateReadOnlyDeepLink(target: ReadOnlyDeepLinkTarget) {
  readOnlyDeepLinkNavigationPending = true;
  try {
    await router.navigate({ to: "/works/$code", params: { code: target.code } });
  } finally {
    readOnlyDeepLinkNavigationPending = false;
  }
}

declare module "@tanstack/react-router" {
  interface Register {
    router: typeof router;
  }
}

function RootRoute() {
  const navigate = useNavigate();
  const { t } = usePresentation();
  const showAndroidPackages = __DLA_TARGET_PLATFORM__ === "android";
  const scannerOnScreen = Boolean(useMatch({ from: "/scanner", shouldThrow: false }));
  const shownPlayer = useMatch({ from: "/library/$installationId/media", shouldThrow: false })?.params.installationId ?? null;
  const newWorks = useLookForNewWorks({
    gateway: __DLA_TARGET_PLATFORM__ === "android" ? undefined : tauriScannerGateway,
    progressGateway: tauriLibraryGateway,
    deliveryGateway,
    windowGateway: tauriSystemGateway,
    scannerOnScreen,
  });
  useLibraryAddRefresh(__DLA_TARGET_PLATFORM__ === "android" ? undefined : tauriLibraryAddGateway);
  const updateWaits = launcherUpdateWaits(useLauncherUpdate(launcherUpdateGateway).data);
  return (
    <>
      <AppShell
      candidate={t("app.candidate")}
      navigation={launcherNavigation(t, showAndroidPackages, newWorks, updateWaits)}
      launchIndicator={(
        <ActiveLaunchPill
          gateway={tauriLibraryGateway}
          onOpenLibrary={() => navigate({ to: "/library" })}
          onChooseProgram={(installationId) => navigate({
            to: "/library/$installationId",
            params: { installationId },
            search: { tab: "general", field: "start" },
          })}
        />
      )}
      mediaDock={(
        <MediaDock
          shownPlayer={shownPlayer}
          onOpenPlayer={(installationId) => navigate({
            to: "/library/$installationId/media",
            params: { installationId },
          })}
        />
      )}
      readerOverlay={<ReaderOverlay gateway={tauriLibraryGateway} />}
      sidebarActivity={(
        <>
          {deliveryGateway ? (
            <DeliveryActivity
              gateway={deliveryGateway}
              catalogGateway={tauriCatalogGateway}
              onOpenDownloads={() => navigate({ to: "/downloads" })}
              onOpenInstallation={(installationId) => navigate({ to: "/library", search: { show: installationId } })}
            />
          ) : null}
          <ScanInstallActivity
            gateway={tauriScannerGateway}
            progressGateway={tauriLibraryGateway}
            catalogGateway={tauriCatalogGateway}
            scannerOnScreen={scannerOnScreen}
            onOpenScanner={() => navigate({ to: "/scanner" })}
            onShowInLibrary={(installationId) => navigate({ to: "/library", search: { show: installationId } })}
          />
        </>
      )}
      onOpenSettings={() => navigate({ to: "/settings", search: { tab: "general" } })}
      search={{
        gateway: tauriSearchGateway,
        catalogGateway: tauriCatalogGateway,
        onOpenWork: (code) => navigate({ to: "/works/$code", params: { code } }),
      }}
      delivery={deliveryGateway ? { gateway: deliveryGateway, onOpenExternal: openUrl } : undefined}
      />
      <CloseLauncherDialog gateway={tauriLibraryGateway} />
      {launcherUpdateGateway ? <LauncherUpdateNotice gateway={launcherUpdateGateway} /> : null}
      <SupportRecoveryNotice
        gateway={tauriSupportGateway}
        onOpenSupport={() => navigate({ to: "/support" })}
      />
    </>
  );
}

function launcherNavigation(
  t: ReturnType<typeof usePresentation>["t"],
  showAndroidPackages: boolean,
  newWorks: number,
  updateWaits: boolean,
): AppShellNavItem[] {
  const items: AppShellNavItem[] = [
    { to: "/", label: t("nav.catalog"), icon: "catalog", exact: true },
    { to: "/library", label: t("nav.library"), icon: "library" },
    {
      to: "/scanner",
      label: t("nav.scanner"),
      icon: "scanner",
      badge: newWorks > 0
        ? { text: newWorks > 99 ? "99+" : String(newWorks), label: t("nav.scannerNew", { count: newWorks }) }
        : undefined,
    },
    { to: "/import", label: t("nav.import"), icon: "import" },
    ...(deliveryGateway
      ? [{ to: "/downloads", label: t("nav.downloads"), icon: "downloads" } satisfies AppShellNavItem]
      : []),
    {
      to: "/settings",
      label: t("nav.settings"),
      icon: "settings",
      group: "secondary",
      dot: updateWaits ? t("nav.settingsUpdate") : undefined,
    },
    { to: "/support", label: t("nav.support"), icon: "support", group: "secondary" },
    { to: "/about", label: t("nav.about"), icon: "about", group: "secondary" },
  ];
  if (showAndroidPackages) {
    items.splice(4, 0, {
      to: "/android-packages",
      label: t("nav.androidPackages"),
      icon: "androidPackage",
    });
  }
  return items;
}

function ScannerRoute() {
  const navigate = scannerRoute.useNavigate();
  const { scan } = scannerRoute.useSearch();
  return (
    <LazyRoute>
      <ScannerPage
        scanOnOpen={scan === "start"}
        onScannedOnOpen={() => navigate({ to: "/scanner", search: {}, replace: true })}
        gateway={tauriScannerGateway}
        libraryGateway={tauriLibraryGateway}
        catalogGateway={tauriCatalogGateway}
        searchGateway={tauriSearchGateway}
        onShowInLibrary={(installationId) => navigate({ to: "/library", search: { show: installationId } })}
        onOpenLibrary={() => navigate({ to: "/library", search: {} })}
        onOpenWork={(code) => navigate({ to: "/works/$code", params: { code } })}
        translationGateway={translationGateway}
        onOpenTranslationSettings={() => navigate({ to: "/settings", search: { tab: "translation" } })}
        onOpenExternal={openUrl}
      />
    </LazyRoute>
  );
}

// The Manage panel opens over the Library, which keeps its lens and view.
function LibraryRoute() {
  const navigate = useNavigate();
  const { show } = libraryRoute.useSearch();
  const manage = useMatch({ from: "/library/$installationId", shouldThrow: false });
  return (
    <LazyRoute>
      <LibraryPage
        gateway={tauriLibraryGateway}
        androidAppGateway={__DLA_TARGET_PLATFORM__ === "android" ? tauriAndroidAppGateway : undefined}
        catalogGateway={tauriCatalogGateway}
        searchGateway={tauriSearchGateway}
        installs={__DLA_TARGET_PLATFORM__ === "android" ? undefined : tauriScannerGateway}
        onFindUpdateOnThisPc={() => navigate({ to: "/scanner", search: { scan: "start" } })}
        addGateway={__DLA_TARGET_PLATFORM__ === "android" ? undefined : tauriLibraryAddGateway}
        manage={manage
          ? {
            installationId: manage.params.installationId,
            tab: manage.search.tab ?? (manage.search.intent === "install" ? "files" : undefined),
            field: manage.search.field,
          }
          : undefined}
        spotlight={show}
        onCloseManage={() => navigate({ to: "/library", search: { show } })}
        onManage={(installationId, tab) =>
          navigate({
            to: "/library/$installationId",
            params: { installationId },
            search: { show, tab },
          })
        }
        onOpenMedia={(installationId) =>
          navigate({
            to: "/library/$installationId/media",
            params: { installationId },
          })
        }
        onOpenWork={(code) => withCoverTransition(() => navigate({ to: "/works/$code", params: { code } }))}
        onOpenOwnWork={(installationId) => withCoverTransition(() => (
          navigate({ to: "/library/$installationId/work", params: { installationId } })
        ))}
        onReinstallAndroidApp={(work) => navigate({
          to: "/android-packages",
          search: { work },
        })}
        translationGateway={translationGateway}
        deliveryGateway={deliveryGateway}
        onOpenTranslationSettings={() => navigate({ to: "/settings", search: { tab: "translation" } })}
        onOpenExternal={openUrl}
      />
    </LazyRoute>
  );
}

function AndroidPackageRoute() {
  const { work } = androidPackageRoute.useSearch();
  const navigate = androidPackageRoute.useNavigate();
  return (
    <LazyRoute>
      <AndroidPackagePage
        gateway={tauriAndroidPackageGateway}
        associationGateway={tauriAndroidAppGateway}
        workCode={work}
        onOpenLibrary={() => navigate({ to: "/library" })}
      />
    </LazyRoute>
  );
}

function ImportRoute() {
  const navigate = importRoute.useNavigate();
  return (
    <LazyRoute>
      <CatalogImportPage
        gateway={tauriCatalogImportGateway}
        onOpenCatalog={() => navigate({ to: "/", search: catalogRouteSearch(defaultCatalogRouteState) })}
      />
    </LazyRoute>
  );
}

function LibraryMediaRoute() {
  const { installationId } = libraryMediaRoute.useParams();
  const navigate = libraryMediaRoute.useNavigate();
  return (
    <LazyRoute>
      <MediaSessionPage
        installationId={installationId}
        gateway={tauriLibraryGateway}
        catalogGateway={tauriCatalogGateway}
        onBack={() => navigate({ to: "/library" })}
      />
    </LazyRoute>
  );
}

function OwnWorkRoute() {
  const { installationId } = ownWorkRoute.useParams();
  const navigate = ownWorkRoute.useNavigate();
  return (
    <LazyRoute>
      <OwnWorkPage
        installationId={installationId}
        gateway={tauriLibraryGateway}
        onBack={() => {
          if (window.history.length > 1) window.history.back();
          else void navigate({ to: "/library" });
        }}
        onEditMetadata={() => navigate({
          to: "/library/$installationId",
          params: { installationId },
          search: { tab: "general" },
        })}
        onOpenScanner={() => navigate({ to: "/scanner" })}
        onOpenInstallation={(target, intent) => navigate({
          to: "/library/$installationId",
          params: { installationId: target },
          search: { intent: intent === "install" ? "install" : undefined },
        })}
        onOpenMedia={(target) => navigate({ to: "/library/$installationId/media", params: { installationId: target } })}
      />
    </LazyRoute>
  );
}

function CatalogRoute() {
  const filters = catalogRoute.useSearch();
  const navigate = catalogRoute.useNavigate();
  const updateRoute = useCallback((
    change: Partial<Pick<typeof filters, "sort" | "timeline" | "month" | "page" | "day">>,
    replace = false,
  ) => {
    if (readOnlyDeepLinkNavigationPending || router.history.location.pathname !== "/") return;
    void navigate({
      search: (current) => ({ ...current, ...change }),
      replace,
    });
  }, [navigate]);

  return (
    <CatalogPage
      filters={filters}
      gateway={tauriCatalogGateway}
      onRouteChange={updateRoute}
      onOpenWork={(code) => withCoverTransition(() => navigate({ to: "/works/$code", params: { code } }))}
    />
  );
}

function WorkRoute() {
  const { code } = workRoute.useParams();
  const navigate = workRoute.useNavigate();
  const { t } = usePresentation();
  const back = () => {
    if (window.history.length > 1) window.history.back();
    else void navigate({ to: "/", search: catalogRouteSearch(defaultCatalogRouteState) });
  };

  return (
    <Suspense fallback={<ModuleLoading label={t("detail.routeLoading")} />}>
      <WorkDetailPage
        code={code}
        gateway={tauriCatalogGateway}
        libraryGateway={tauriLibraryGateway}
        onBack={back}
        onOpenCatalog={() => navigate({ to: "/", search: catalogRouteSearch(defaultCatalogRouteState) })}
        onOpenWork={(nextCode) =>
          navigate({ to: "/works/$code", params: { code: nextCode } })
        }
        onOpenScanner={() => navigate({ to: "/scanner" })}
        onOpenInstallation={(installationId, intent) => navigate({
          to: "/library/$installationId",
          params: { installationId },
          search: { intent: intent === "install" ? "install" : undefined },
        })}
        onOpenMedia={(installationId) => navigate({
          to: "/library/$installationId/media",
          params: { installationId },
        })}
        deliveryGateway={deliveryGateway}
        installs={__DLA_TARGET_PLATFORM__ === "android" ? undefined : tauriScannerGateway}
        onFindUpdateOnThisPc={() => navigate({ to: "/scanner", search: { scan: "start" } })}
        onInstallAndroidApp={__DLA_TARGET_PLATFORM__ === "android"
          ? (work) => navigate({ to: "/android-packages", search: { work } })
          : undefined}
        onOpenExternal={openUrl}
      />
    </Suspense>
  );
}

function LazyRoute({ children }: { children: ReactNode }) {
  const { t } = usePresentation();
  return <Suspense fallback={<ModuleLoading label={t("app.routeLoading")} />}>{children}</Suspense>;
}

function ModuleLoading({ label }: { label: string }) {
  return (
    <main className="work-detail-loading" aria-live="polite" aria-label={label}>
      <div className="work-detail-loading-layout"><span /><span /></div>
      <div className="route-loading-overlay"><i /><strong>{label}</strong></div>
    </main>
  );
}
