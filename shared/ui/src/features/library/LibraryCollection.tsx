import { useVirtualizer } from "@tanstack/react-virtual";
import { FolderOpen, ListChecks, Play } from "lucide-react";
import { memo, useLayoutEffect, useRef, useState, type CSSProperties } from "react";

import type { CatalogWork } from "../catalog";
import { usePresentation } from "../../preferences/PresentationProvider";
import type { MessageKey } from "../../i18n/catalogs";
import { LibraryArtwork } from "./LibraryArtwork";
import { LibraryCoverFlags } from "./LibraryCoverFlags";
import { effectiveIdentity } from "./libraryPresentation";
import type { ManageTab } from "./LibraryManageDrawer";
import {
  libraryContentKind,
  libraryDisplayCreator,
  libraryDisplayCode,
  libraryDisplayTitle,
} from "./libraryHome";
import { useOwnWork } from "./ownWorkDetails";
import { LibraryWorkMenu } from "./LibraryWorkMenu";
import { mediaActionMessageKey } from "./mediaSession";
import {
  launchActivityIsActive,
  type Installation,
  type InstallationHealthReport,
  type InstallationHealthState,
  type LibraryGateway,
  type LaunchActionKind,
  type LaunchActivity,
  type LibraryLaunchTotals,
  type MediaResume,
} from "./types";
import { LibraryPlayTime } from "./LibraryPlayTime";
import { NowPlayingBars } from "./NowPlayingBars";

export interface LibraryCollectionEntry {
  installation: Installation;
  work?: CatalogWork;
  action: LaunchActionKind | null;
  resume: MediaResume | null;
  latestLaunch: Pick<LaunchActivity, "status"> | null;
  launchTotals: LibraryLaunchTotals | null;
  /** Installed files, or the scanned files of a work that was not unpacked. */
  fileCount: number;
  health: InstallationHealthReport | null;
  /** The catalog has a newer release than the one unpacked. */
  updateAvailable?: boolean;
  /** An installed add-on with no program the player chose: its action opens its folder (ADR 0106). */
  opensFolder?: boolean;
}

export function LibraryCollection({
  entries,
  activatingInstallationId,
  selectedId,
  onSelect,
  onActivate,
  onManage,
  onOpenWork,
  onBrowse,
}: {
  entries: LibraryCollectionEntry[];
  activatingInstallationId: string | null;
  /** The work shown in the featured spot, marked on its card. */
  selectedId: string | null;
  onSelect: (installationId: string) => void;
  onActivate: (entry: LibraryCollectionEntry) => void;
  onManage: (installationId: string, tab: ManageTab) => void | Promise<void>;
  onOpenWork: (code: string) => void | Promise<void>;
  onBrowse?: (installationId: string) => void;
}) {
  const { t } = usePresentation();
  const gridRef = useRef<HTMLDivElement>(null);
  const [scrollElement, setScrollElement] = useState<HTMLElement | null>(null);
  const [columnCount, setColumnCount] = useState(1);
  const [scrollMargin, setScrollMargin] = useState(0);
  const rowCount = Math.ceil(entries.length / columnCount);
  // The grid exists only with entries, so it is measured again when it appears.
  const gridShown = entries.length > 0;
  const rowVirtualizer = useVirtualizer({
    count: rowCount,
    getScrollElement: () => scrollElement,
    estimateSize: () => 330,
    overscan: 2,
    scrollMargin,
  });

  useLayoutEffect(() => {
    const grid = gridRef.current;
    if (!grid) return;
    const scroller = grid.closest<HTMLElement>(".library-page");
    setScrollElement(scroller);
    const measure = () => {
      const width = grid.getBoundingClientRect().width;
      setColumnCount(libraryGridColumnCount(width));
      if (scroller) {
        const gridBox = grid.getBoundingClientRect();
        const scrollerBox = scroller.getBoundingClientRect();
        setScrollMargin(gridBox.top - scrollerBox.top + scroller.scrollTop);
      }
    };
    measure();
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(measure);
    observer?.observe(grid);
    if (scroller) observer?.observe(scroller);
    window.addEventListener("resize", measure);
    return () => {
      observer?.disconnect();
      window.removeEventListener("resize", measure);
    };
  }, [gridShown]);

  return (
    <section className="library-collection" aria-labelledby="library-collection-title">
      <header className="library-section-heading">
        <div>
          <span>{t("library.home.collectionEyebrow")}</span>
          <h2 id="library-collection-title">{t("library.home.collection")}</h2>
          <p>{t("library.home.collectionHelp")}</p>
        </div>
      </header>

      {gridShown ? (
        <div
          className="library-collection-grid library-collection-grid-virtual"
          ref={gridRef}
          style={{
            "--library-grid-columns": columnCount,
            height: `${rowVirtualizer.getTotalSize()}px`,
          } as CSSProperties}
        >
          {rowVirtualizer.getVirtualItems().map((virtualRow) => {
            const start = virtualRow.index * columnCount;
            return (
              <div
                className="library-collection-virtual-row"
                data-index={virtualRow.index}
                key={virtualRow.key}
                ref={rowVirtualizer.measureElement}
                style={{ transform: `translateY(${virtualRow.start - scrollMargin}px)` }}
              >
                {entries.slice(start, start + columnCount).map((entry) => (
                  <LibraryCollectionCard
                    entry={entry}
                    busy={activatingInstallationId === entry.installation.id}
                    selected={selectedId === entry.installation.id}
                    onSelect={onSelect}
                    onActivate={onActivate}
                    onManage={onManage}
                    onOpenWork={onOpenWork}
                    onBrowse={onBrowse}
                    key={entry.installation.id}
                  />
                ))}
              </div>
            );
          })}
        </div>
      ) : (
        <p className="library-collection-empty">{t("library.home.filterEmpty")}</p>
      )}
    </section>
  );
}

export function libraryGridColumnCount(width: number): number {
  if (width <= 0) return 1;
  if (width < 360) return 1;
  if (width < 680) return 2;
  return Math.max(1, Math.floor((width + 16) / 226));
}

// Virtual rows re-render on every scroll tick; the card builds its own
// handlers so unchanged entries are skipped.
const LibraryCollectionCard = memo(function LibraryCollectionCard({
  entry,
  busy,
  selected,
  onSelect: selectInstallation,
  onActivate: activateEntry,
  onManage: manageInstallation,
  onOpenWork: openWorkCode,
  onBrowse: browseInstallation,
}: {
  entry: LibraryCollectionEntry;
  busy: boolean;
  selected: boolean;
  onSelect: (installationId: string) => void;
  onActivate: (entry: LibraryCollectionEntry) => void;
  onManage: (installationId: string, tab: ManageTab) => void | Promise<void>;
  onOpenWork: (code: string) => void | Promise<void>;
  onBrowse?: (installationId: string) => void;
}) {
  const { locale, showPlayTime, t } = usePresentation();
  const preferEnglish = locale !== "ja-JP";
  const { action, installation, work, resume } = entry;
  const onActivate = () => activateEntry(entry);
  const onManage = (tab: ManageTab) => void manageInstallation(installation.id, tab);
  const own = useOwnWork();
  const onOpenWork = work
    ? () => void openWorkCode(work.code)
    : own.openPage ? () => own.openPage!(installation.id) : undefined;
  const onBrowse = browseInstallation ? () => browseInstallation(installation.id) : undefined;
  const details = own.details(installation.id);
  const title = libraryDisplayTitle(installation, work, preferEnglish);
  const creator = libraryDisplayCreator(work, preferEnglish, details);
  const code = libraryDisplayCode(installation, details);
  const kind = libraryContentKind(installation, action);
  const progress = resumePercent(resume);
  const running = entry.latestLaunch !== null
    && launchActivityIsActive(entry.latestLaunch.status);
  const activateLabel = action && action !== "launch_executable"
    ? t(mediaActionMessageKey(action))
    : action === "launch_executable"
      ? t("detail.play")
      : entry.opensFolder
        ? t("addon.openFolder")
        : t("library.setUp");

  return (
    <article className="library-collection-card" data-library-kind={kind}>
      {/* The glow sits outside the notched cover, which would clip it. */}
      <div className="library-collection-frame">
        <button
          className="library-collection-cover"
          type="button"
          aria-current={selected || undefined}
          onClick={() => selectInstallation(installation.id)}
        >
          <LibraryArtwork kind={kind} title={title} work={work} cover={own.coverUrl(installation.id)} />
          <span className="library-collection-shade" aria-hidden="true" />
          <LibraryCoverFlags kind={kind} code={effectiveIdentity(installation)} />
          <CollectionStateChip entry={entry} />
          <NowPlayingBars installationId={installation.id} alwaysVisible={kind === "audio"} />
          {progress !== null ? (
            <span className="library-collection-progress" aria-label={t("library.shelf.progress", { percent: progress })}>
              <i style={{ width: `${progress}%` }} />
            </span>
          ) : null}
        </button>
      </div>
      <div className="library-collection-copy">
        <strong title={title}>{title}</strong>
        <span className="library-collection-meta">
          <span title={creator}>{creator}</span>
          {code ? <code>{code}</code> : null}
          {entry.updateAvailable
            ? <span className="library-collection-update">{t("update.mark")}</span>
            : null}
        </span>
        {showPlayTime && entry.launchTotals ? <LibraryPlayTime totals={entry.launchTotals} /> : null}
      </div>
      <footer>
        <button className="library-collection-action" type="button" disabled={busy || running} onClick={onActivate}>
          {action
            ? <Play fill="currentColor" aria-hidden="true" />
            : entry.opensFolder ? <FolderOpen aria-hidden="true" /> : <ListChecks aria-hidden="true" />}
          {busy
            ? t("detail.launching")
            : running
              ? t("library.launchStatus.running")
              : resume
                ? t("library.home.resume")
                : activateLabel}
        </button>
        <LibraryWorkMenu
          className="library-collection-menu"
          title={title}
          onOpenWork={onOpenWork}
          ownWork={!work}
          onManage={onManage}
          onBrowse={onBrowse}
        />
      </footer>
    </article>
  );
});

function CollectionStateChip({ entry }: { entry: LibraryCollectionEntry }) {
  const { t } = usePresentation();
  const state = collectionState(entry);
  if (!state) return null;
  return (
    <span className={`library-collection-state library-collection-state-${state}`}>
      {state === "running" ? <i className="library-collection-state-dot" aria-hidden="true" /> : null}
      {t(stateLabels[state])}
    </span>
  );
}

type CollectionState =
  | "running"
  | "review"
  | "new"
  | Exclude<InstallationHealthState, "unknown" | "healthy" | "needs_review">;

const stateLabels: Record<CollectionState, MessageKey> = {
  running: "library.launchStatus.running",
  review: "library.status.needsReview",
  new: "library.state.new",
  missing_files: "library.maintenance.state.missing_files",
  modified_files: "library.maintenance.state.modified_files",
  moved: "library.maintenance.state.moved",
  inaccessible: "library.maintenance.state.inaccessible",
  repairable: "library.maintenance.state.repairable",
};

export function collectionState(entry: LibraryCollectionEntry): CollectionState | null {
  if (entry.latestLaunch && launchActivityIsActive(entry.latestLaunch.status)) return "running";
  if (entry.health && !["unknown", "healthy", "needs_review"].includes(entry.health.state)) {
    return entry.health.state as CollectionState;
  }
  if (entry.installation.status === "needs_review") return "review";
  if (!entry.resume && !entry.latestLaunch) return "new";
  return null;
}

function resumePercent(resume: MediaResume | null): number | null {
  if (!resume || resume.durationMs === null || resume.durationMs <= 0) return null;
  return Math.round(Math.max(0, Math.min(100, (resume.positionMs / resume.durationMs) * 100)));
}
