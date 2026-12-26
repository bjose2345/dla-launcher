import { useVirtualizer } from "@tanstack/react-virtual";
import { memo, useState, type CSSProperties } from "react";

import type { CatalogWork } from "../catalog";
import { usePresentation } from "../../preferences/PresentationProvider";
import { addonBaseTitle } from "./AddonParts";
import { addonForKey } from "./addons";
import { LibraryCardStack } from "./LibraryCardStack";
import { LibraryCollectionCover } from "./LibraryCollectionCover";
import { groupOf } from "./libraryGroups";
import type { ManageTab } from "./LibraryManageDrawer";
import {
  libraryContentKind,
  libraryDisplayCreator,
  libraryDisplayCode,
  libraryDisplayTitle,
} from "./libraryHome";
import { useOwnWork } from "./ownWorkDetails";
import { LibraryEntryAction } from "./LibraryEntryAction";
import { LibraryWorkMenu } from "./LibraryWorkMenu";
import type {
  AddonWork,
  GameVersion,
  Installation,
  InstallationHealthReport,
  LaunchActionKind,
  LaunchActivity,
  LibraryLaunchTotals,
  MediaResume,
} from "./types";
import { LibraryPlayTime } from "./LibraryPlayTime";
import { useScrolledRows } from "./useScrolledRows";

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
  /** The catalog's newer release than the one unpacked. */
  update?: GameVersion | null;
  /** An installed add-on with no program the player chose: its action opens its folder (ADR 0106). */
  opensFolder?: boolean;
  /** The game this work is an add-on of. */
  addonBase?: AddonWork | null;
  /** The add-on is in that game. */
  inGame?: boolean;
  /** That game, for an add-on in it that has no program of its own: its shelf card plays the game. */
  plays?: LibraryCollectionEntry;
  /** The game runs only on Windows, so this system cannot start it. */
  windowsOnly?: boolean;
  /** When it was last started, played or read, where that is known. */
  lastOpenedAt?: string | null;
  /** What the work's folder takes on the disk, once that is known. */
  sizeBytes?: number | null;
  /** The add-ons the list and the grid keep with this game (ADR 0125). */
  addons?: LibraryCollectionEntry[];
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
  const gridShown = entries.length > 0;
  const { rowsRef, scrollElement, columnCount, scrollMargin } = useScrolledRows<HTMLDivElement>(
    gridShown,
    libraryGridColumnCount,
  );
  const [fronts, setFronts] = useState<ReadonlyMap<string, string>>(new Map());
  const turn = (gameId: string, frontId: string) => setFronts((held) => new Map(held).set(gameId, frontId));
  // The stack that holds the featured work turns to it once, and stays free to turn on.
  const holder = groupOf(entries, selectedId);
  const turnedTo = holder?.addons ? selectedId : null;
  const [turnedFor, setTurnedFor] = useState<string | null>(null);
  if (turnedTo !== turnedFor) {
    setTurnedFor(turnedTo);
    if (holder && turnedTo) turn(holder.installation.id, turnedTo);
  }
  const rowCount = Math.ceil(entries.length / columnCount);
  const rowVirtualizer = useVirtualizer({
    count: rowCount,
    getScrollElement: () => scrollElement,
    estimateSize: () => 330,
    overscan: 2,
    scrollMargin,
  });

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
          ref={rowsRef}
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
                {entries.slice(start, start + columnCount).map((entry, column) => (
                  <LibraryCollectionCard
                    entry={entry}
                    busy={activatingInstallationId === entry.installation.id}
                    selectedId={entry === holder ? selectedId : null}
                    frontId={fronts.get(entry.installation.id) ?? entry.installation.id}
                    lastInRow={columnCount > 1 && column === columnCount - 1}
                    onTurn={turn}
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
  selectedId,
  frontId,
  lastInRow,
  onTurn,
  onSelect,
  onActivate,
  onManage,
  onOpenWork,
  onBrowse,
}: {
  entry: LibraryCollectionEntry;
  busy: boolean;
  /** The featured work, where this card holds it. */
  selectedId: string | null;
  /** The work in front of the stack, for a game with add-ons. */
  frontId: string;
  lastInRow: boolean;
  onTurn: (gameId: string, frontId: string) => void;
  onSelect: (installationId: string) => void;
  onActivate: (entry: LibraryCollectionEntry) => void;
  onManage: (installationId: string, tab: ManageTab) => void | Promise<void>;
  onOpenWork: (code: string) => void | Promise<void>;
  onBrowse?: (installationId: string) => void;
}) {
  const { locale, showPlayTime, t } = usePresentation();
  const preferEnglish = locale !== "ja-JP";
  const own = useOwnWork();
  const shown = entry.addons?.find((addon) => addon.installation.id === frontId) ?? entry;
  const { addonBase, installation, work } = shown;
  const details = own.details(installation.id);
  const title = libraryDisplayTitle(installation, work, preferEnglish);
  const creator = libraryDisplayCreator(work, preferEnglish, details);
  const code = libraryDisplayCode(installation, details);
  const about = addonBase
    ? t(addonForKey(addonBase.relationType), { base: addonBaseTitle(addonBase, preferEnglish) })
    : creator;
  const browse = onBrowse ? () => onBrowse(installation.id) : undefined;
  return (
    <article className="library-collection-card" data-library-kind={libraryContentKind(installation, shown.action)}>
      {/* The glow sits outside the notched cover, which would clip it. */}
      <div className="library-collection-frame">
        {entry.addons ? (
          <LibraryCardStack
            game={entry}
            addons={entry.addons}
            frontId={installation.id}
            selectedId={selectedId}
            lastInRow={lastInRow}
            onTurn={(next) => onTurn(entry.installation.id, next)}
            onSelect={onSelect}
            onBrowse={onBrowse}
          />
        ) : <LibraryCollectionCover entry={entry} selected={selectedId !== null} onSelect={onSelect} />}
      </div>
      <div className="library-collection-copy">
        <strong title={title}>{title}</strong>
        <span className="library-collection-meta">
          <span title={about}>{about}</span>
          {code && !addonBase ? <code>{code}</code> : null}
          {shown.update
            ? <span className="library-collection-update">{t("update.mark")}</span>
            : null}
        </span>
        {showPlayTime
          ? shown.launchTotals
            ? <LibraryPlayTime totals={shown.launchTotals} />
            : <span className="library-play-time" aria-hidden="true" />
          : null}
      </div>
      <footer>
        <LibraryEntryAction
          className="library-collection-action"
          entry={entry}
          busy={busy}
          title={entry.addons ? libraryDisplayTitle(entry.installation, entry.work, preferEnglish) : undefined}
          onActivate={() => onActivate(entry)}
        />
        <LibraryWorkMenu
          className="library-collection-menu"
          title={title}
          onOpenWork={work
            ? () => void onOpenWork(work.code)
            : own.openPage ? () => own.openPage!(installation.id) : undefined}
          ownWork={!work}
          onManage={(tab) => void onManage(installation.id, tab)}
          onBrowse={shown === entry ? browse : undefined}
          addon={shown !== entry && browse ? [{ label: t("addon.openFolder"), onSelect: browse }] : undefined}
        />
      </footer>
    </article>
  );
});
