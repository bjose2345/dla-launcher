import { replaceEqualDeep, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlertTriangle,
  CheckCircle2,
  FolderCog,
  FolderOpen,
  FolderSearch2,
  LoaderCircle,
  OctagonAlert,
  RefreshCw,
  Square,
} from "lucide-react";
import { memo, useEffect, useMemo, useRef, useState, type ComponentProps } from "react";

import { Notice, type NoticeAction } from "../../app/Notice";
import { useGatewaySubscription } from "../../app/useGatewaySubscription";
import { PathText } from "../../app/PathText";
import { ProgressBar } from "../../app/ProgressBar";
import { displayPath } from "../../displayPath";
import { formatByteSize } from "../../formatByteSize";
import { evidenceReasonMessageKey } from "../../i18n/domainLabels";
import type { MessageKey } from "../../i18n/catalogs";
import { usePresentation } from "../../preferences/PresentationProvider";
import { catalogKeys } from "../catalog/catalogQueryKeys";
import { workTitle } from "../catalog/localizedNames";
import type { CatalogDetailGateway, CatalogWork } from "../catalog/types";
import { addonBaseShown, useAddonNeeds, withTheirBases } from "../library/addons";
import { LibraryManageDrawer, type ManageTab } from "../library/LibraryManageDrawer";
import type { LibraryGateway } from "../library/types";
import { usePackagePreparationProgress } from "../library/usePackagePreparationProgress";
import type { SearchGateway } from "../search/types";
import type { TranslationGateway } from "../translation/types";
import { ScanFindingRow, type RowOutcome } from "./ScanFindingRow";
import {
  forgetListed,
  readScannerMemory,
  rememberListed,
  rememberSeen,
  unseenFindings,
  useScannerMemory,
} from "./scannerMemory";
import {
  findingName,
  findingWorkCodes,
  groupFindings,
  type FindingSection,
} from "./scanFindings";
import type {
  AddScanFinding,
  ScanAddResult,
  ScanExtent,
  ScanFinding,
  ScanFindingList,
  ScanInstall,
  ScanProgress,
  ScanSessionView,
  ScannerGateway,
} from "./types";
import {
  scanFindingsKey,
  scanInstallIsActive,
  scanIsActive,
  scannerLatestKey,
  scannerRootPreferenceKey,
} from "./types";
import { acceptScanInstallView, useScanInstalls } from "./useScanInstalls";

const SETTLE_POLL_MS = 300;
const NO_FINDINGS: ScanFinding[] = [];

interface ScannerNotice {
  tone: "success" | "problem";
  title: string;
  detail?: string;
  actions: NoticeAction[];
}

/**
 * Scan a folder, then add what it holds in one step per work. Folders join
 * the Library at once; archives install in the background. Setup happens in
 * the Library afterwards.
 */
export function ScannerPage({
  gateway,
  libraryGateway,
  catalogGateway,
  searchGateway,
  onShowInLibrary,
  onOpenLibrary,
  onOpenWork,
  translationGateway,
  onOpenTranslationSettings,
  onOpenExternal,
  scanOnOpen,
  onScannedOnOpen,
}: {
  gateway: ScannerGateway;
  libraryGateway: LibraryGateway;
  catalogGateway: Pick<CatalogDetailGateway, "readWorks">;
  searchGateway?: Pick<SearchGateway, "search">;
  /** Opens the Library with this work in its featured spot. */
  onShowInLibrary: (installationId: string) => void;
  onOpenLibrary: () => void;
  onOpenWork?: (code: string) => void;
  /** Game translation, where the launcher can start games. */
  translationGateway?: TranslationGateway;
  onOpenTranslationSettings?: () => void;
  onOpenExternal?: (url: string) => Promise<void>;
  /** Scans the usual folder on opening, as when the user came to look for a newer archive. */
  scanOnOpen?: boolean;
  /** Called once that scan was started, so opening the page again does not scan again. */
  onScannedOnOpen?: () => void;
}) {
  const { locale, t } = usePresentation();
  const queryClient = useQueryClient();
  const preferEnglish = locale !== "ja-JP";
  // What only the scan's own reports say: where it is and how far.
  const [live, setLive] = useState<{ sessionId: string; path: string | null; extent: ScanExtent | null } | null>(null);
  const [outcomes, setOutcomes] = useState<Record<string, RowOutcome>>({});
  const [notice, setNotice] = useState<ScannerNotice | null>(null);
  const [managing, setManaging] = useState<{ installationId: string; tab: ManageTab } | null>(null);
  const memory = useScannerMemory();
  // What the user had on screen before this visit; the rest of a list is new.
  const [seenBefore] = useState(() => readScannerMemory().seen);

  const latest = useQuery({
    queryKey: scannerLatestKey,
    queryFn: () => gateway.readLatest(),
    refetchInterval: (query) => scanIsActive(query.state.data?.session.status) ? 750 : false,
  });
  const rootPreference = useQuery({
    queryKey: scannerRootPreferenceKey,
    queryFn: () => gateway.readRootPreference(),
  });
  const view = latest.data;
  const active = scanIsActive(view?.session.status);
  const automatic = Boolean(view && memory.automatic.includes(view.session.id));
  // A look the launcher takes by itself leaves the last complete list of its
  // folder on screen, and one that does not finish leaves it there.
  const shown = view?.session.status === "completed"
    ? view
    : automatic && memory.listed?.root.id === view?.root.id ? memory.listed : null;
  const looking = automatic && active && shown !== null;
  const scanning = active && !looking;
  const stopped = Boolean(view && !active && !shown && !automatic);
  const shownId = shown?.session.id;
  const findings = useQuery({
    queryKey: scanFindingsKey(shownId),
    queryFn: () => gateway.listFindings(shownId!),
    // The look rewrites what this list was read from; it is read again after.
    enabled: Boolean(shownId) && !looking,
    placeholderData: (previous) => previous?.rootId === shown?.root.id ? previous : undefined,
  });
  // A kept list whose session was pruned can no longer be read: it is
  // forgotten, and the page shows the folder as one to scan.
  const keptUnreadable = findings.isError && Boolean(shown) && shown?.session.id !== view?.session.id;
  useEffect(() => {
    if (keptUnreadable && shownId) forgetListed(shownId);
  }, [keptUnreadable, shownId]);
  const reported = scanning ? undefined : shown ?? view;
  const issueCount = reported?.session.counters.recoverableErrors ?? 0;
  const issues = useQuery({
    queryKey: ["scanner", "issues", reported?.session.id],
    queryFn: () => gateway.browseIssues({ sessionId: reported!.session.id, limit: 50, offset: 0 }),
    enabled: Boolean(reported) && issueCount > 0,
  });
  const installs = useScanInstalls(gateway);
  const progress = usePackagePreparationProgress(libraryGateway);
  const list = findings.data?.findings ?? NO_FINDINGS;
  const readOutcomes = useMemo<Record<string, RowOutcome>>(
    () => ({ ...listedOutcomes(list, installs.data?.installs ?? [], findings.data?.rootId), ...outcomes }),
    [list, installs.data, findings.data?.rootId, outcomes],
  );
  // One install moving on leaves the outcomes of the other rows the same objects.
  const keptOutcomesRef = useRef(readOutcomes);
  const rowOutcomes = replaceEqualDeep(keptOutcomesRef.current, readOutcomes);
  keptOutcomesRef.current = rowOutcomes;
  const codes = useMemo(() => [...new Set([
    ...findingWorkCodes(list),
    ...Object.values(rowOutcomes).flatMap((outcome) => (
      outcome.kind !== "refused" && outcome.workCode ? [outcome.workCode] : []
    )),
  ])].sort(), [list, rowOutcomes]);
  const works = useQuery({
    queryKey: catalogKeys.works(codes),
    queryFn: () => catalogGateway.readWorks(codes),
    enabled: codes.length > 0,
    staleTime: 5 * 60_000,
  });
  const workByCode = useMemo(
    () => new Map<string, CatalogWork>((works.data ?? []).map((work) => [work.code, work])),
    [works.data],
  );
  // Read under the Library's keys: a base joining the Library, from here or
  // a download, wakes its add-ons' rows without a new scan.
  const addons = useAddonNeeds(libraryGateway, codes);

  const shownBefore = useRef(shown);
  useEffect(() => {
    const before = shownBefore.current;
    shownBefore.current = shown;
    if (!shown || before?.session.id === shown.session.id) return;
    // What the user did on the list stays when a look renews it.
    if (before?.root.id === shown.root.id && readScannerMemory().automatic.includes(shown.session.id)) return;
    setOutcomes({});
  }, [shown]);

  useEffect(() => {
    if (view) rememberListed(view);
  }, [view]);

  const shownList = findings.data;
  useEffect(() => {
    if (shownList) rememberSeen(shownList.rootId, shownList.findings.map((finding) => finding.key));
  }, [shownList]);

  // A look rewrites what the list on screen was read from, file by file, so a
  // change waits for it to end. It then applies to the list the look read, or
  // to the list on screen when the look did not finish. A look is stopped only
  // by a scan the user starts in its place, which takes the list away and the
  // change with it: then there is no session to apply to.
  const settledSessionId = async (): Promise<string | null> => {
    const isLook = (scan: ScanSessionView | null) => Boolean(scan && readScannerMemory().automatic.includes(scan.session.id));
    let current = queryClient.getQueryData<ScanSessionView | null>(scannerLatestKey) ?? null;
    const waited = isLook(current) && scanIsActive(current?.session.status);
    while (current && scanIsActive(current.session.status) && isLook(current)) {
      await new Promise((resolve) => setTimeout(resolve, SETTLE_POLL_MS));
      current = await gateway.readLatest();
      queryClient.setQueryData(scannerLatestKey, current);
    }
    if (current?.session.status === "completed" && current.root.id === shown?.root.id) return current.session.id;
    const takenOver = !isLook(current) || (waited && current?.session.status === "cancelled");
    return takenOver ? null : shownId ?? null;
  };

  const acceptStartedScan = async (started: ScanSessionView | null) => {
    if (!started) return;
    setLive(null);
    setNotice(null);
    queryClient.setQueryData(scannerLatestKey, started);
    await queryClient.invalidateQueries({ queryKey: scannerLatestKey });
  };
  const startPreferred = useMutation({
    mutationFn: async () => {
      const selected = await gateway.preparePreferredRoot();
      return gateway.start(selected.accessHandle);
    },
    onSuccess: acceptStartedScan,
  });
  const startSelected = useMutation({
    mutationFn: async () => {
      const selected = await gateway.selectRoot();
      if (!selected) return null;
      return gateway.start(selected.accessHandle);
    },
    onSuccess: acceptStartedScan,
  });
  const cancel = useMutation({ mutationFn: (id: string) => gateway.cancel(id) });

  useGatewaySubscription(
    gateway.subscribeProgress.bind(gateway),
    (update) => {
      queryClient.setQueryData<ScanSessionView | null>(scannerLatestKey, (current) => mergeProgress(current, update));
      setLive(scanIsActive(update.status)
        ? { sessionId: update.sessionId, path: update.currentRelativePath, extent: update.extent ?? null }
        : null);
      if (!scanIsActive(update.status)) {
        void queryClient.invalidateQueries({ queryKey: scannerLatestKey });
      }
    },
    [gateway],
  );

  const refreshLibrary = async () => {
    await Promise.all([
      queryClient.invalidateQueries({ queryKey: ["library"] }),
      queryClient.invalidateQueries({ queryKey: ["scanner", "findings"] }),
    ]);
  };

  // A work removed from the Library in the panel can be added here again.
  const closeManaging = async () => {
    const closed = managing;
    setManaging(null);
    if (!closed || !shownId) return;
    const settled = await settledSessionId();
    if (!settled) return;
    const fresh = await queryClient.fetchQuery({
      queryKey: scanFindingsKey(settled),
      queryFn: () => gateway.listFindings(settled),
    });
    setOutcomes((current) => {
      const next = { ...current };
      for (const [key, outcome] of Object.entries(current)) {
        if (outcome.kind === "refused" || outcome.installationId !== closed.installationId) continue;
        if (!fresh.findings.find((finding) => finding.key === key)?.inLibrary) delete next[key];
      }
      return next;
    });
  };

  const titleOf = (finding: ScanFinding | undefined, pickedCode?: string | null) => {
    if (!finding) return "";
    const code = pickedCode ?? finding.workCode;
    const work = code ? workByCode.get(code) : undefined;
    return work ? workTitle(work, preferEnglish) : findingName(finding, findings.data?.rootPath ?? "");
  };

  const ensureInstallFolder = async (items: AddScanFinding[]) => {
    const archives = items.some((item) => list.find((finding) => finding.key === item.key)?.kind === "archive");
    if (!archives || installs.data?.installFolder) return true;
    const chosen = await gateway.selectInstallFolder();
    if (chosen) acceptScanInstallView(queryClient, chosen);
    return Boolean(chosen?.installFolder);
  };

  const add = useMutation({
    mutationFn: async (items: AddScanFinding[]) => {
      const ready = await ensureInstallFolder(items);
      const allowed = ready
        ? items
        : items.filter((item) => list.find((finding) => finding.key === item.key)?.kind !== "archive");
      if (!allowed.length) return { results: [] as ScanAddResult[], skipped: items.length };
      const target = await settledSessionId();
      if (!target) return { results: [] as ScanAddResult[], skipped: 0 };
      const response = await gateway.addFindings(target, allowed);
      acceptScanInstallView(queryClient, response.installs);
      return { results: response.results, skipped: items.length - allowed.length };
    },
    onSuccess: async ({ results, skipped }, items) => {
      const picked = (key: string) => items.find((item) => item.key === key)?.workCode ?? null;
      setOutcomes((current) => {
        const next = { ...current };
        for (const result of results) {
          if (result.outcome === "added" && result.installationId) {
            next[result.key] = { kind: "added", installationId: result.installationId, workCode: picked(result.key) };
          } else if (result.outcome === "installing" && result.installationId) {
            next[result.key] = {
              kind: "installing",
              installationId: result.installationId,
              workCode: picked(result.key),
            };
          } else if (result.outcome === "refused") {
            next[result.key] = { kind: "refused", refusal: result.refusal ?? "failed" };
          } else {
            delete next[result.key];
          }
        }
        return next;
      });
      setNotice(addNotice(results, skipped, items));
      await refreshLibrary();
    },
  });

  const undo = useMutation({
    mutationFn: async (keys: string[]) => {
      for (const key of keys) {
        const outcome = rowOutcomes[key];
        // An update names a work that was in the Library before, and stays.
        if (!outcome || outcome.kind === "refused" || outcome.kind === "updating") continue;
        const install = installs.data?.installs.find((item) => item.installationId === outcome.installationId);
        if (outcome.kind === "installing" && install && scanInstallIsActive(install.status)) {
          acceptScanInstallView(queryClient, await gateway.cancelInstall(outcome.installationId));
        } else if (outcome.kind === "installing" && (install?.status === "installed" || install?.status === "needs_review")) {
          await libraryGateway.uninstallInstallation(outcome.installationId);
        } else if (install?.status !== "cancelled") {
          await libraryGateway.removeInstallation(outcome.installationId);
        }
      }
      return keys;
    },
    onSuccess: async (keys) => {
      setOutcomes((current) => {
        const next = { ...current };
        for (const key of keys) delete next[key];
        return next;
      });
      setNotice(null);
      await refreshLibrary();
    },
  });

  const ignore = useMutation({
    mutationFn: ({ key, ignored }: { key: string; ignored: boolean }) =>
      gateway.setFindingIgnored(findings.data!.rootId, key, ignored),
    onSuccess: async (_, { key, ignored }) => {
      queryClient.setQueryData<ScanFindingList>(scanFindingsKey(shownId), (current) => current && {
        ...current,
        findings: current.findings.map((finding) => finding.key === key ? { ...finding, ignored } : finding),
      });
      await queryClient.invalidateQueries({ queryKey: scanFindingsKey(shownId) });
    },
  });

  const addNotice = (results: ScanAddResult[], skipped: number, items: AddScanFinding[]): ScannerNotice | null => {
    const finding = (key: string) => list.find((item) => item.key === key);
    const picked = (key: string) => items.find((item) => item.key === key)?.workCode ?? null;
    const added = results.filter((result) => result.outcome === "added" || result.outcome === "installing");
    const installing = results.filter((result) => result.outcome === "installing");
    const refused = results.filter((result) => result.outcome === "refused");
    const keys = added.map((result) => result.key);
    const undoAction: NoticeAction = { label: t("scanner.undo"), onClick: () => undo.mutate(keys) };
    if (added.length > 1) {
      return {
        tone: "success",
        title: t("scanner.notice.addedMany", { count: added.length.toLocaleString(locale) }),
        detail: installing.length
          ? t("scanner.notice.installingMany", { count: installing.length.toLocaleString(locale) })
          : undefined,
        actions: [undoAction, { label: t("scanner.notice.openLibrary"), onClick: onOpenLibrary, primary: true }],
      };
    }
    const single = added[0];
    // An archive's own row and the sidebar follow its install.
    if (single?.outcome === "installing") return null;
    if (single) {
      const title = titleOf(finding(single.key), picked(single.key));
      const id = single.installationId!;
      return {
        tone: "success",
        title: t("scanner.notice.added", { title }),
        detail: t("scanner.notice.addedHelp"),
        actions: [
          undoAction,
          { label: t("scanner.notice.openLibrary"), onClick: () => onShowInLibrary(id), primary: true },
        ],
      };
    }
    const already = results.find((result) => result.outcome === "already_in_library");
    if (already?.installationId) {
      const id = already.installationId;
      return {
        tone: "success",
        title: t("scanner.notice.already", { title: titleOf(finding(already.key)) }),
        actions: [{ label: t("scanner.notice.openLibrary"), onClick: () => onShowInLibrary(id), primary: true }],
      };
    }
    if (refused[0]) {
      return {
        tone: "problem",
        title: t("scanner.notice.refused", { title: titleOf(finding(refused[0].key)) }),
        detail: refused[0].detail ? t("common.technicalDetail", { detail: refused[0].detail }) : undefined,
        actions: [],
      };
    }
    if (skipped) {
      return { tone: "problem", title: t("scanner.notice.needsInstallFolder"), actions: [] };
    }
    return null;
  };

  const starting = startPreferred.isPending || startSelected.isPending;
  const canScanDefault = !scanning && !starting && !rootPreference.isPending && Boolean(rootPreference.data?.canPrepare);
  const [scannedOnOpen, setScannedOnOpen] = useState(false);
  useEffect(() => {
    if (!scanOnOpen || scannedOnOpen || !canScanDefault) return;
    setScannedOnOpen(true);
    startPreferred.mutate();
    onScannedOnOpen?.();
    // The scan starts once, when it first can.
  }, [scanOnOpen, scannedOnOpen, canScanDefault]);
  const requestError = startPreferred.error ?? startSelected.error ?? cancel.error ?? add.error ?? undo.error
    ?? ignore.error ?? (keptUnreadable ? null : findings.error) ?? latest.error;
  const groups = useMemo(() => groupFindings(
    list,
    new Set(Object.keys(rowOutcomes)),
    new Set(Object.keys(rowOutcomes).filter((key) => rowOutcomes[key]?.kind === "updating")),
  ), [list, rowOutcomes]);
  // Of two archives of one work, "Add all" takes the newer release only, and
  // an add-on only with its base, already installed or added with it. An
  // add-on whose base is an archive waits for that install in the queue, so
  // only an add-on that is an archive itself can go with such a base.
  const readyToAdd = useMemo(() => withTheirBases(groups.ready.filter((finding) => (
    !rowOutcomes[finding.key]
      && !finding.inLibrary
      && !groups.ready.some((other) => (
        other.workCode !== null
          && other.workCode === finding.workCode
          && Boolean(finding.release && other.release && other.release.day > finding.release.day)
      ))
  )), (finding) => finding.workCode, addons.needs, (addon, base) => (
    addon.kind === "archive" || base.kind !== "archive"
  )), [addons.needs, groups, rowOutcomes]);
  // A base found in this scan but not added reads as not installed yet.
  const listedCodes = useMemo(
    () => new Set(list.flatMap((finding) => finding.workCode?.toLocaleLowerCase() ?? [])),
    [list],
  );
  const listedInstalls = installs.data?.installs;
  const addonBases = useSteadyMap(useMemo(() => new Map([...addons.needs].map(([code, need]) => (
    [code, addonBaseShown(need, listedInstalls, listedCodes)] as const
  ))), [addons.needs, listedCodes, listedInstalls]));
  // The first of an installation is its row's, so it is set last.
  const installById = useMemo(
    () => new Map([...(listedInstalls ?? [])].reverse().map((install) => [install.installationId, install])),
    [listedInstalls],
  );
  const busy = add.isPending || undo.isPending || ignore.isPending;
  const rootPath = findings.data?.rootPath ?? shown?.root.displayPath ?? "";
  const unseen = useMemo(() => new Set(shownList
    ? unseenFindings(shownList.findings, seenBefore[shownList.rootId]).map((finding) => finding.key)
    : []), [shownList, seenBefore]);
  const isNew = (finding: ScanFinding) => unseen.has(finding.key) && !rowOutcomes[finding.key];
  const newCount = list.filter(isNew).length;
  const archivesFound = list.some((finding) => finding.kind === "archive" && !finding.inLibrary && !finding.ignored);
  // The folder the last scan read is the one the main button scans: again.
  const scannedDefault = Boolean(view && rootPreference.data?.displayPath === view.root.displayPath);

  const rowActions: ScannerRowActions = {
    add: (item) => add.mutate([item]),
    update: async (finding, keepOld) => {
      const inLibrary = finding.inLibrary!;
      const target = await settledSessionId();
      if (!target) return;
      acceptScanInstallView(
        queryClient,
        await gateway.updateFromFinding!(target, finding.key, keepOld),
      );
      setOutcomes((current) => ({
        ...current,
        [finding.key]: {
          kind: "updating",
          installationId: inLibrary.installationId,
          workCode: inLibrary.workCode ?? finding.workCode,
        },
      }));
    },
    ignore: (finding, ignored) => ignore.mutate({ key: finding.key, ignored }),
    undo: (finding) => undo.mutate([finding.key]),
    manage: (installationId, tab) => setManaging({ installationId, tab }),
    showInLibrary: onShowInLibrary,
    openWork: (code) => onOpenWork?.(code),
  };
  const rowActionsRef = useRef(rowActions);
  rowActionsRef.current = rowActions;

  const row = (finding: ScanFinding) => {
    const outcome = rowOutcomes[finding.key];
    const installationId = outcome && outcome.kind !== "refused" ? outcome.installationId : null;
    return (
      <ScannerRow
        finding={finding}
        rootPath={rootPath}
        works={workByCode}
        addonNeeds={addons.needs}
        addonBases={addonBases}
        outcome={outcome}
        install={installationId ? installById.get(installationId) : undefined}
        progress={installationId && progress.data?.installationId === installationId ? progress.data : null}
        busy={busy}
        isNew={isNew(finding)}
        catalogGateway={catalogGateway}
        searchGateway={searchGateway}
        updates={Boolean(gateway.updateFromFinding && shownId)}
        opensWorks={onOpenWork !== undefined}
        actionsRef={rowActionsRef}
        key={finding.key}
      />
    );
  };

  return (
    <main className="scanner-page">
      <section className="page-masthead has-actions scanner-masthead">
        <div className="page-masthead-title">
          <span className="page-eyebrow"><FolderSearch2 aria-hidden="true" />{t("scanner.eyebrow")}</span>
          <h1>{t("scanner.heading")}</h1>
        </div>
        <div className="scanner-actions">
          {scanning && view ? (
            <button
              className="app-button is-solid-danger"
              type="button"
              disabled={cancel.isPending}
              onClick={() => cancel.mutate(view.session.id)}
            >
              {cancel.isPending
                ? <LoaderCircle className="app-spin" aria-hidden="true" />
                : <Square fill="currentColor" aria-hidden="true" />}
              {t("scanner.cancel")}
            </button>
          ) : (
            <>
              <button className="app-button is-quiet" type="button" disabled={starting} onClick={() => startSelected.mutate()}>
                {startSelected.isPending ? <LoaderCircle className="app-spin" aria-hidden="true" /> : <FolderOpen aria-hidden="true" />}
                {t("scanner.chooseFolder")}
              </button>
              <button
                className="app-button is-quiet is-primary"
                type="button"
                disabled={!canScanDefault}
                onClick={() => startPreferred.mutate()}
              >
                {startPreferred.isPending
                  ? <LoaderCircle className="app-spin" aria-hidden="true" />
                  : scannedDefault ? <RefreshCw aria-hidden="true" /> : <FolderCog aria-hidden="true" />}
                {t(scannedDefault ? "scanner.scanAgain" : "scanner.scanDefault")}
              </button>
            </>
          )}
        </div>
      </section>

      <div className="scanner-body">
        {requestError ? (
          <div className="app-callout" role="alert">
            <OctagonAlert aria-hidden="true" />
            <span>{t("common.requestFailed", { error: String(requestError) })}</span>
          </div>
        ) : null}

        {!view && latest.isPending ? <ScannerLoading /> : null}

        {!latest.isPending && !shown && !scanning && !stopped ? (
          <section className="scanner-empty">
            <span className="scanner-empty-mark"><FolderSearch2 aria-hidden="true" /></span>
            <h2>{t("scanner.emptyTitle")}</h2>
            <p>{t("scanner.description")}</p>
            <small>{t("scanner.emptyHelp")}</small>
            {rootPreference.data?.displayPath ? (
              <small><PathText text={(path) => t("scanner.defaultFolderIs", { path })} path={rootPreference.data.displayPath} /></small>
            ) : null}
          </section>
        ) : null}

        {view && scanning ? (
          <ScanProgressCard
            path={view.root.displayPath}
            checkedFiles={view.session.counters.inspectedFiles}
            extent={live?.sessionId === view.session.id ? live.extent : null}
            current={live?.sessionId === view.session.id ? live.path : null}
          />
        ) : null}

        {view && stopped ? (
          <div className="app-callout is-warning" role="status">
            <AlertTriangle aria-hidden="true" />
            <span>
              {t("scanner.stopped")}
              {view.session.fatalErrorMessage
                ? ` ${t("common.technicalDetail", { detail: view.session.fatalErrorMessage })}`
                : ""}
            </span>
          </div>
        ) : null}

        {shown ? (
          <>
            <div className="scan-summary">
              <p>
                <CheckCircle2 aria-hidden="true" />
                <span>
                  <strong><code className="app-path">{displayPath(rootPath)}</code></strong>
                  {t("scanner.summary.done", {
                    files: shown.session.counters.inspectedFiles.toLocaleString(locale),
                    works: list.length.toLocaleString(locale),
                  })}
                  {issueCount > 0 ? ` · ${t("scanner.summary.issues", { count: issueCount.toLocaleString(locale) })}` : ""}
                  {newCount > 0 ? ` · ${t("scanner.summary.new", { count: newCount.toLocaleString(locale) })}` : ""}
                </span>
              </p>
              {looking ? (
                <p className="scan-looking" role="status">
                  <LoaderCircle className="app-spin" aria-hidden="true" />
                  <span>{t("scanner.looking")}</span>
                </p>
              ) : null}
              {archivesFound ? (
                <p className="scan-install-folder">
                  <span>
                    {installs.data?.installFolder
                      ? <PathText text={(path) => t("scanner.installFolder", { path })} path={installs.data.installFolder} />
                      : t("scanner.installFolderMissing")}
                  </span>
                  <button
                    className="scan-text-button is-link"
                    type="button"
                    onClick={async () => {
                      const chosen = await gateway.selectInstallFolder();
                      if (chosen) acceptScanInstallView(queryClient, chosen);
                    }}
                  >
                    {t(installs.data?.installFolder ? "scanner.changeInstallFolder" : "scanner.chooseInstallFolder")}
                  </button>
                </p>
              ) : null}
            </div>

            {findings.isPending ? <ScannerLoading /> : null}
            {findings.isSuccess && list.length === 0 ? (
              <p className="scan-nothing">{t("scanner.summary.nothing")}</p>
            ) : null}

            {(["update", "ready", "choose", "unknown", "blocked"] as FindingSection[]).map((section) => (
              groups[section].length ? (
                <section className="scan-section" key={section}>
                  <header>
                    <h2>{t(sectionKey(section))}</h2>
                    <span className={`scan-count is-${section}`}>{groups[section].length.toLocaleString(locale)}</span>
                    {section === "ready" && readyToAdd.length > 1 ? (
                      <button
                        className="app-button"
                        type="button"
                        disabled={busy || !addons.answered}
                        onClick={() => add.mutate(readyToAdd.map((finding) => ({ key: finding.key })))}
                      >
                        {t("scanner.addAll", { count: readyToAdd.length.toLocaleString(locale) })}
                      </button>
                    ) : null}
                  </header>
                  <div className="scan-list">{groups[section].map(row)}</div>
                </section>
              ) : null
            ))}

            {(["library", "ignored"] as FindingSection[]).map((section) => (
              groups[section].length ? (
                <details className="scan-section is-folded" key={section} open={section === "library"}>
                  <summary>
                    <h2>{t(sectionKey(section))}</h2>
                    <span className="scan-count">{groups[section].length.toLocaleString(locale)}</span>
                  </summary>
                  <div className="scan-list">{groups[section].map(row)}</div>
                </details>
              ) : null
            ))}
          </>
        ) : null}

        {reported && issues.data?.items.length ? (
          <details className="scan-section is-folded">
            <summary>
              <h2>{t("scanner.section.issues")}</h2>
              <span className="scan-count is-blocked">{issueCount.toLocaleString(locale)}</span>
            </summary>
            <ul className="scan-issues">
              {issues.data.items.map((issue) => (
                <li key={issue.id}>
                  <code>{issue.relativePath ?? displayPath(reported.root.displayPath)}</code>
                  <span>{t(evidenceReasonMessageKey(issue.code))}</span>
                </li>
              ))}
            </ul>
          </details>
        ) : null}
      </div>

      {managing ? (
        <LibraryManageDrawer
          installationId={managing.installationId}
          initialTab={managing.tab}
          gateway={libraryGateway}
          catalogGateway={catalogGateway}
          searchGateway={searchGateway}
          installs={gateway}
          translationGateway={translationGateway}
          onClose={() => void closeManaging()}
          onOpenWork={onOpenWork}
          onOpenTranslationSettings={onOpenTranslationSettings}
          onOpenExternal={onOpenExternal}
        />
      ) : null}

      {notice ? (
        <Notice
          tone={notice.tone}
          title={notice.title}
          detail={notice.detail}
          actions={notice.actions}
          onClose={() => setNotice(null)}
        />
      ) : null}
    </main>
  );
}

interface ScannerRowActions {
  add: (item: AddScanFinding) => void;
  update: (finding: ScanFinding, keepOld: boolean) => Promise<void>;
  ignore: (finding: ScanFinding, ignored: boolean) => void;
  undo: (finding: ScanFinding) => void;
  manage: (installationId: string, tab: ManageTab) => void;
  showInLibrary: (installationId: string) => void;
  openWork: (code: string) => void;
}

/** Memoised: a scan reports several times a second over hundreds of rows. */
const ScannerRow = memo(function ScannerRow({ updates, opensWorks, actionsRef, ...row }: Omit<
  ComponentProps<typeof ScanFindingRow>,
  "onAdd" | "onUpdate" | "onIgnore" | "onUndo" | "onManage" | "onShowInLibrary" | "onOpenWork"
> & {
  /** Whether the page can update a work in the Library from its archive. */
  updates: boolean;
  opensWorks: boolean;
  actionsRef: { readonly current: ScannerRowActions };
}) {
  const { finding } = row;
  return (
    <ScanFindingRow
      {...row}
      onAdd={(item) => actionsRef.current.add(item)}
      onUpdate={updates && finding.inLibrary
        ? (keepOld) => actionsRef.current.update(finding, keepOld)
        : undefined}
      onIgnore={(ignored) => actionsRef.current.ignore(finding, ignored)}
      onUndo={() => actionsRef.current.undo(finding)}
      onManage={(installationId, tab) => actionsRef.current.manage(installationId, tab)}
      onShowInLibrary={(installationId) => actionsRef.current.showInLibrary(installationId)}
      onOpenWork={opensWorks ? (code) => actionsRef.current.openWork(code) : undefined}
    />
  );
});

/** The map from before while the new one says the same, for what compares by identity. */
function useSteadyMap<Key, Value>(next: ReadonlyMap<Key, Value>): ReadonlyMap<Key, Value> {
  const keptRef = useRef(next);
  const kept = keptRef.current;
  if (kept.size !== next.size || [...next].some(([key, value]) => kept.get(key) !== value)) keptRef.current = next;
  return keptRef.current;
}

/**
 * A running scan: how far it is once the folder has been counted, and the
 * file it is at. Until then, and where the scanner does not count, the bar
 * sweeps and the files checked so far stand in.
 */
function ScanProgressCard({
  path,
  checkedFiles,
  extent,
  current,
}: {
  path: string;
  checkedFiles: number;
  extent: ScanExtent | null;
  current: string | null;
}) {
  const { locale, t } = usePresentation();
  const count = (value: number) => value.toLocaleString(locale);
  const percent = !extent
    ? null
    : extent.totalBytes > 0
      ? Math.floor((100 * extent.checkedBytes) / extent.totalBytes)
      : extent.totalFiles > 0 ? Math.floor((100 * checkedFiles) / extent.totalFiles) : 100;
  return (
    <section className="scan-progress">
      <div className="scan-progress-head">
        <h2>
          <LoaderCircle className="app-spin" aria-hidden="true" />
          <PathText text={(shown) => t("scanner.progress.title", { path: shown })} path={path} />
        </h2>
        {percent === null ? null : <strong>{`${percent}%`}</strong>}
      </div>
      <ProgressBar percent={percent} label={t("scanner.progress.label")} />
      <div className="scan-progress-counts">
        {extent ? (
          <>
            <span>{t("scanner.progress.filesOf", { done: count(checkedFiles), total: count(extent.totalFiles) })}</span>
            <span>{t("scanner.progress.bytesOf", {
              done: formatByteSize(extent.checkedBytes, locale),
              total: formatByteSize(extent.totalBytes, locale),
            })}</span>
          </>
        ) : (
          <span>{checkedFiles > 0
            ? t("scanner.progress.files", { count: count(checkedFiles) })
            : t("scanner.progress.counting")}</span>
        )}
      </div>
      {current ? <code title={current}>{current}</code> : null}
    </section>
  );
}

function ScannerLoading() {
  const { t } = usePresentation();
  return (
    <div className="scanner-loading">
      <LoaderCircle className="app-spin" aria-hidden="true" /><span>{t("scanner.loading")}</span>
    </div>
  );
}

function sectionKey(section: FindingSection): MessageKey {
  switch (section) {
    case "update": return "scanner.section.update";
    case "ready": return "scanner.section.ready";
    case "choose": return "scanner.section.choose";
    case "unknown": return "scanner.section.unknown";
    case "blocked": return "scanner.section.blocked";
    case "library": return "scanner.section.library";
    case "ignored": return "scanner.section.ignored";
  }
}

/**
 * What the install list says of each finding, for rows the page holds no
 * outcome for: the list outlives the page and every scan. An install belongs
 * to the finding of its scanned folder and key, as keys repeat across folders
 * but stay stable across scans of one, and the newest install of a finding is
 * last. A finished install counts while the Library still holds its work, and
 * a cancelled one leaves the row as before.
 */
function listedOutcomes(
  findings: ScanFinding[],
  installs: ScanInstall[],
  rootId: string | undefined,
): Record<string, RowOutcome> {
  const listed: Record<string, RowOutcome> = {};
  if (!rootId) return listed;
  const newest = new Map(installs.filter((item) => item.rootId === rootId).map((item) => [item.key, item]));
  for (const finding of findings) {
    const install = newest.get(finding.key);
    if (!install || install.status === "cancelled") continue;
    const library = finding.inLibrary;
    const finished = install.status === "installed" || install.status === "needs_review";
    if (finished && library?.installationId !== install.installationId) continue;
    const updating = Boolean(library && !library.sameFiles && library.installationId === install.installationId);
    listed[finding.key] = {
      kind: updating ? "updating" : "installing",
      installationId: install.installationId,
      workCode: (updating ? library?.workCode : null) ?? install.workCode,
    };
  }
  return listed;
}

function mergeProgress(current: ScanSessionView | null | undefined, progress: ScanProgress): ScanSessionView | null {
  if (!current || current.session.id !== progress.sessionId) return current ?? null;
  return {
    ...current,
    session: {
      ...current.session,
      status: progress.status,
      counters: progress.counters,
    },
  };
}
