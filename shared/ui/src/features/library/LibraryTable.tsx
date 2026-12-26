import { useVirtualizer } from "@tanstack/react-virtual";
import { ArrowDown, ArrowUp, CalendarPlus, Clock3, HardDrive, History, RefreshCw } from "lucide-react";
import { memo, useMemo, useState, type ReactNode } from "react";

import type { MessageKey } from "../../i18n/catalogs";
import { usePresentation } from "../../preferences/PresentationProvider";
import { formatByteSize } from "../../formatByteSize";
import { ArchiveTranslationBadge } from "../translation/TranslatedWorks";
import { addonBaseTitle, AddonInMark } from "./AddonParts";
import { addonForKey } from "./addons";
import { versionLabel } from "./GameCheatsTab";
import { LibraryArtwork } from "./LibraryArtwork";
import type { LibraryCollectionEntry } from "./LibraryCollection";
import { LibraryKindTag } from "./LibraryCoverFlags";
import { LibraryEntryAction } from "./LibraryEntryAction";
import type { ManageTab } from "./LibraryManageDrawer";
import { playTimeLabel } from "./LibraryPlayTime";
import { LibraryWorkMenu } from "./LibraryWorkMenu";
import {
  dayLabel,
  libraryContentKind,
  libraryDisplayCode,
  libraryDisplayCreator,
  libraryDisplayTitle,
  resumePercent,
  resumePlaceLabel,
} from "./libraryHome";
import { LibraryAddonRows, shownAddons } from "./LibraryAddonRows";
import { groupOf } from "./libraryGroups";
import { effectiveIdentity } from "./libraryPresentation";
import {
  defaultLibrarySorting,
  librarySorts,
  nextLibrarySorting,
  readLibrarySorting,
  sortLibraryRows,
  writeLibrarySorting,
  type LibrarySort,
} from "./librarySort";
import { useOwnWork } from "./ownWorkDetails";
import { useScrolledRows } from "./useScrolledRows";

const sortLabels: Record<LibrarySort, MessageKey> = {
  lastOpened: "library.sort.lastOpened",
  title: "library.sort.title",
  circle: "library.sort.circle",
  playTime: "library.sort.playTime",
  size: "detail.files.size",
  added: "catalog.dateAdded",
};

/** The Library as wide rows: each work's cover melting into its row, its facts, and its main button. */
export function LibraryList({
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
  /** The work shown in the featured spot, marked on its row. */
  selectedId: string | null;
  onSelect: (installationId: string) => void;
  onActivate: (entry: LibraryCollectionEntry) => void;
  onManage: (installationId: string, tab: ManageTab) => void | Promise<void>;
  onOpenWork: (code: string) => void | Promise<void>;
  onBrowse?: (installationId: string) => void;
}) {
  const { locale, showPlayTime, t } = usePresentation();
  const preferEnglish = locale !== "ja-JP";
  const own = useOwnWork();
  const [kept, setKept] = useState(readLibrarySorting);
  const sized = entries.some((entry) => typeof entry.sizeBytes === "number");
  const sorting = (!showPlayTime && kept.by === "playTime") || (!sized && kept.by === "size")
    ? defaultLibrarySorting
    : kept;
  const rows = useMemo(() => {
    const sorted = (unsorted: LibraryCollectionEntry[]) => sortLibraryRows(unsorted.map((entry) => ({
      entry,
      title: libraryDisplayTitle(entry.installation, entry.work, preferEnglish),
      creator: libraryDisplayCreator(entry.work, preferEnglish, own.details(entry.installation.id)),
    })), sorting, locale);
    return sorted(entries).map((row) => ({ ...row, addons: row.entry.addons ? sorted(row.entry.addons) : [] }));
  }, [entries, own, preferEnglish, sorting, locale]);
  const [openGames, setOpenGames] = useState<ReadonlySet<string>>(new Set());
  const setOpen = (gameId: string, open: boolean) => setOpenGames((held) => {
    const next = new Set(held);
    if (open) next.add(gameId);
    else next.delete(gameId);
    return next;
  });
  // The group that holds a featured add-on opens for it once, and may be closed again.
  const holder = groupOf(entries, selectedId);
  const openedTo = holder && holder.installation.id !== selectedId ? selectedId : null;
  const [openedFor, setOpenedFor] = useState<string | null>(null);
  if (openedTo !== openedFor) {
    setOpenedFor(openedTo);
    const addons = openedTo === null ? [] : rows.find((row) => row.entry === holder)!.addons;
    const place = addons.findIndex((addon) => addon.entry.installation.id === openedTo);
    if (holder && place >= 0 && place >= shownAddons(false, addons.length)) setOpen(holder.installation.id, true);
  }
  const shown = rows.length > 0;
  const { rowsRef, scrollElement, scrollMargin } = useScrolledRows<HTMLDivElement>(shown);
  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scrollElement,
    getItemKey: (index) => rows[index]!.entry.installation.id,
    estimateSize: (index) => {
      const { addons, entry } = rows[index]!;
      return addons.length
        ? 158 + 66 * shownAddons(openGames.has(entry.installation.id), addons.length)
        : 146;
    },
    overscan: 3,
    scrollMargin,
  });

  if (!shown) return <p className="library-collection-empty">{t("library.home.filterEmpty")}</p>;

  return (
    <section className="library-list" aria-label={t("library.home.collection")}>
      <div className="library-list-sorts" role="group" aria-label={t("catalog.sortBy")}>
        <span aria-hidden="true">{t("catalog.sortBy")}</span>
        {librarySorts.filter((by) => (
          (showPlayTime || by !== "playTime") && (sized || by !== "size")
        )).map((by) => {
          const used = sorting.by === by;
          return (
            <button
              type="button"
              key={by}
              aria-pressed={used}
              onClick={() => {
                const next = nextLibrarySorting(sorting, by);
                setKept(next);
                writeLibrarySorting(next);
              }}
            >
              {t(sortLabels[by])}
              {used ? (
                <>
                  <span className="library-unseen">
                    {", "}{t(sorting.descending ? "library.sort.descending" : "library.sort.ascending")}
                  </span>
                  {sorting.descending ? <ArrowDown aria-hidden="true" /> : <ArrowUp aria-hidden="true" />}
                </>
              ) : null}
            </button>
          );
        })}
      </div>
      <div className="library-list-rows" ref={rowsRef} role="list" style={{ height: `${virtualizer.getTotalSize()}px` }}>
        {virtualizer.getVirtualItems().map((item) => {
          const { entry, title, creator, addons } = rows[item.index]!;
          return (
            <div
              className="library-list-item"
              role="listitem"
              aria-posinset={item.index + 1}
              aria-setsize={rows.length}
              data-index={item.index}
              key={item.key}
              ref={virtualizer.measureElement}
              style={{ transform: `translateY(${item.start - scrollMargin}px)` }}
            >
              <LibraryListRow
                entry={entry}
                title={title}
                creator={creator}
                sortedBy={sorting.by}
                busy={activatingInstallationId === entry.installation.id}
                selected={selectedId === entry.installation.id}
                onSelect={onSelect}
                onActivate={onActivate}
                onManage={onManage}
                onOpenWork={onOpenWork}
                onBrowse={onBrowse}
              />
              {addons.length ? (
                <LibraryAddonRows
                  game={title}
                  addons={addons}
                  open={openGames.has(entry.installation.id)}
                  onOpen={(open) => setOpen(entry.installation.id, open)}
                  selectedId={selectedId}
                  onSelect={onSelect}
                  onManage={onManage}
                  onOpenWork={onOpenWork}
                  onBrowse={onBrowse}
                />
              ) : null}
            </div>
          );
        })}
      </div>
    </section>
  );
}

// Virtual rows re-render on every scroll tick; the row builds its own
// handlers so unchanged entries are skipped.
const LibraryListRow = memo(function LibraryListRow({
  entry,
  title,
  creator,
  sortedBy,
  busy,
  selected,
  onSelect,
  onActivate,
  onManage,
  onOpenWork,
  onBrowse,
}: {
  entry: LibraryCollectionEntry;
  title: string;
  creator: string;
  sortedBy: LibrarySort;
  busy: boolean;
  selected: boolean;
  onSelect: (installationId: string) => void;
  onActivate: (entry: LibraryCollectionEntry) => void;
  onManage: (installationId: string, tab: ManageTab) => void | Promise<void>;
  onOpenWork: (code: string) => void | Promise<void>;
  onBrowse?: (installationId: string) => void;
}) {
  const { locale, showPlayTime, t } = usePresentation();
  const own = useOwnWork();
  const { action, addonBase, installation, launchTotals, resume, work } = entry;
  const code = libraryDisplayCode(installation, own.details(installation.id));
  const kind = libraryContentKind(installation, action);
  const progress = resumePercent(resume);
  const added = sortedBy === "added" || !entry.lastOpenedAt;
  const played = showPlayTime && launchTotals ? playTimeLabel(launchTotals.totalDurationMs, t) : null;

  return (
    <article className="library-list-row" data-library-kind={kind} data-selected={selected || undefined}>
      <span className="library-list-cover">
        <LibraryArtwork kind={kind} title={title} work={work} cover={own.coverUrl(installation.id)} />
      </span>
      <div className="library-list-copy">
        <button
          className="library-list-title"
          type="button"
          title={title}
          aria-current={selected || undefined}
          onClick={() => onSelect(installation.id)}
        >
          {title}
        </button>
        <span className="library-list-about">
          <LibraryKindTag kind={kind} addonType={addonBase?.relationType} className="library-list-kind" />
          <ArchiveTranslationBadge code={effectiveIdentity(installation)} className="library-flag is-translation" />
          {entry.windowsOnly ? (
            <span className="library-list-windows-only">{t("runtime.windowsOnly.chip")}</span>
          ) : null}
          {addonBase && entry.inGame ? (
            <AddonInMark relationType={addonBase.relationType} className="library-list-in" />
          ) : null}
          {addonBase ? (
            <span className="library-list-circle">
              {t(addonForKey(addonBase.relationType), { base: addonBaseTitle(addonBase, locale !== "ja-JP") })}
            </span>
          ) : creator ? <span className="library-list-circle" title={creator}>{creator}</span> : null}
          {code ? <code>{code}</code> : null}
        </span>
        <span className="library-list-facts">
          <Fact
            icon={added ? <CalendarPlus aria-hidden="true" /> : <History aria-hidden="true" />}
            label={t(added ? "catalog.dateAdded" : "library.sort.lastOpened")}
            value={dayLabel(added ? installation.discoveredAt : entry.lastOpenedAt!, locale, t)}
          />
          {progress !== null && !(sortedBy === "playTime" && played) ? (
            <Fact icon={<ProgressRing percent={progress} />} label={t("library.list.progress")} value={`${progress}%`} />
          ) : played ? <Fact icon={<Clock3 aria-hidden="true" />} label={t("library.sort.playTime")} value={played} /> : null}
          {typeof entry.sizeBytes === "number" ? (
            <Fact icon={<HardDrive aria-hidden="true" />} label={t("detail.files.size")} value={formatByteSize(entry.sizeBytes, locale)} />
          ) : null}
          {resume ? (
            <span className="library-list-place">
              <small>
                {resumePlaceLabel(resume.action, resume.relativePath, resume.positionMs, resume.durationMs, t)}
              </small>
              {progress === null ? null : <span className="library-bar"><i style={{ width: `${progress}%` }} /></span>}
            </span>
          ) : null}
        </span>
      </div>
      <div className="library-list-actions">
        {entry.update ? (
          <button className="library-list-update" type="button" onClick={() => onSelect(installation.id)}>
            <RefreshCw aria-hidden="true" />
            {t("update.toVersionShort", { version: versionLabel(entry.update) })}
          </button>
        ) : null}
        <LibraryEntryAction
          className="library-list-action"
          entry={entry}
          busy={busy}
          title={title}
          onActivate={() => onActivate(entry)}
        />
        <LibraryWorkMenu
          className="library-list-menu"
          title={title}
          onOpenWork={work
            ? () => void onOpenWork(work.code)
            : own.openPage ? () => own.openPage!(installation.id) : undefined}
          ownWork={!work}
          onManage={(tab) => void onManage(installation.id, tab)}
          onBrowse={onBrowse ? () => onBrowse(installation.id) : undefined}
        />
      </div>
    </article>
  );
});

function Fact({ icon, label, value }: { icon: ReactNode; label: string; value: string }) {
  return (
    <span className="library-list-fact">
      {icon}
      <span><small>{label}</small>{" "}<b>{value}</b></span>
    </span>
  );
}

function ProgressRing({ percent }: { percent: number }) {
  return (
    <svg className="library-list-ring" viewBox="0 0 20 20" aria-hidden="true">
      <circle cx="10" cy="10" r="7.5" />
      <circle cx="10" cy="10" r="7.5" pathLength="100" strokeDasharray={`${percent} 100`} />
    </svg>
  );
}
