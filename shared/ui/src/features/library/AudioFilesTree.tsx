import { defaultRangeExtractor, useVirtualizer } from "@tanstack/react-virtual";
import { Check, ChevronRight, File, FileText, Folder, FolderOpen, Image, ListMusic, Music, Play, Plus } from "lucide-react";
import {
  memo,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type RefObject,
  type KeyboardEvent as ReactKeyboardEvent,
} from "react";

import { formatByteSize } from "../../formatByteSize";
import { pluralText } from "../../i18n/pluralText";
import { usePresentation } from "../../preferences/PresentationProvider";
import {
  audioFilesRows,
  audioSetName,
  isWhatPlays,
  parentFolder,
  playedByFolder,
  playsWhole,
  type AudioFilesRow,
} from "./audioFiles";
import { formatPlaybackTime } from "./audioPlayer";
import { findInName, rowsFound } from "./audioSearch";
import { isTooLargeToPlay } from "./audioSource";
import type { AudioLengths, AudioTracksState } from "./audioTracks";
import { MiddleCutName } from "./MiddleCutName";
import type { AudioFiles, AudioSource } from "./types";
import { useLengthsInSight } from "./useLengthsInSight";

/** As `audio-player.css` has them. */
const ROW_HEIGHT = 34;
const TAB_BAR_HEIGHT = 40;
const SELECT_ROW_HEIGHT = 34;
const SELECT_BAR_HEIGHT = 54;

const FILE_ICONS = { audio: Music, picture: Image, text: FileText, other: File };

/** A row and what can be done with it. */
interface ShownRow {
  row: AudioFilesRow;
  /** What its play button or a click on the file plays. */
  play: { source: AudioSource; startAt: string | null } | null;
  /** The track that plays, or what holds it. */
  playing: boolean;
  /** The innermost folder or set the track is in, which says so. */
  innermost: boolean;
  tooLarge: boolean;
  /** Just what plays, so there is nothing to change. */
  chosen: boolean;
  /** The tracks its box ticks; null outside select mode and for what has none. */
  ticks: string[] | null;
  ticked: boolean | "mixed";
  /** The tracks its "+" adds to the player's list; null in select mode and for what has none. */
  adds: string[] | null;
  /** All of them are in the list. */
  listed: boolean;
  /** Only says where the tracks found are, and does nothing. */
  heading: boolean;
}

/** The folder a row is in, or -1. */
function outerRow(rows: readonly ShownRow[], at: number): number {
  const level = rows[at]!.row.level;
  let index = at - 1;
  while (index >= 0 && rows[index]!.row.level >= level) index -= 1;
  return index;
}

/**
 * The work's real folders and files (ADR 0117), a tree for the keyboard and
 * for screen readers with one row in the Tab order. In select mode its rows
 * have boxes and nothing in it plays. While tracks are searched for it has
 * those found, under their folders.
 */
export function AudioFilesTree({
  files,
  state: { playing, expanded, limited },
  lengths,
  track,
  selected,
  listed,
  search,
  found,
  enterRef,
  onExpand,
  onPlay,
  onTick,
  onAdd,
  onNeedLengths,
}: {
  files: AudioFiles;
  state: AudioTracksState;
  lengths: AudioLengths;
  /** The track that plays. */
  track: string | null;
  /** The ticked tracks, in select mode. */
  selected: ReadonlySet<string> | null;
  /** The tracks in the player's list; null while it is not read. */
  listed: ReadonlySet<string> | null;
  /** What is searched for, to mark it. */
  search: string;
  /** The tracks found; null without a search. */
  found: ReadonlySet<string> | null;
  /** Set to what moves the focus to the first track. */
  enterRef: RefObject<(() => void) | null>;
  onExpand: (folder: string, open: boolean) => void;
  onPlay: (source: AudioSource, startAt: string | null) => void;
  onTick: (tracks: string[], on: boolean) => void;
  onAdd: (tracks: string[]) => void;
  onNeedLengths: (paths: string[]) => void;
}) {
  const { t } = usePresentation();
  const treeRef = useRef<HTMLDivElement>(null);
  const [focused, setFocused] = useState<string | null>(null);
  const searching = found !== null;
  const selecting = selected !== null;
  const everyRow = useMemo(() => (searching ? audioFilesRows(files, null) : null), [files, searching]);
  const treeRows = useMemo(
    () => (found && everyRow ? rowsFound(everyRow, found) : audioFilesRows(files, expanded)),
    [everyRow, expanded, files, found],
  );
  const folds = (everyRow ?? treeRows).some((row) => "expanded" in row && row.expanded !== null);
  const usableTracks = useMemo(() => {
    const sizes = new Map(files.files.map((file) => [file.path, file.sizeBytes]));
    const fits = (path: string) => !isTooLargeToPlay(sizes.get(path) ?? null, limited);
    return {
      folders: new Map([...playedByFolder(files)].map(([folder, paths]) => [folder, paths.filter(fits)])),
      sets: new Map(files.sets.map((set) => [set, set.tracks.filter(fits)])),
    };
  }, [files, limited]);
  const rows = useMemo(() => {
    const folders = new Map(files.folders.map((folder) => [folder.path, folder]));
    const sets = files.sets;
    const from = treeRows.find((row) => row.kind === "file" && row.file.path === track);
    const inSet = sets.find((set) => set.own && track !== null && set.tracks.includes(track));
    const trackFolder = track === null ? null : parentFolder(track);
    const tick = (paths: string[] | undefined): Pick<ShownRow, "ticks" | "ticked"> => {
      if (!selected || !paths || paths.length === 0) return { ticks: null, ticked: false };
      const count = paths.filter((path) => selected.has(path)).length;
      return { ticks: paths, ticked: count === 0 ? false : count === paths.length ? true : "mixed" };
    };
    const add = (paths: string[] | undefined): Pick<ShownRow, "adds" | "listed"> => {
      if (selected || !listed || !paths || paths.length === 0) return { adds: null, listed: false };
      return { adds: paths, listed: paths.every((path) => listed.has(path)) };
    };
    return treeRows.map<ShownRow>((row) => {
      if (row.kind === "folder" || row.kind === "set") {
        const target = row.kind === "folder" ? row.folder : row.set;
        const source: AudioSource = row.kind === "set" ? row.set.source : { kind: "folder", of: row.folder.path };
        const plays = playsWhole(target, limited);
        const chosen = isWhatPlays(files, playing, source);
        const tracks = row.kind === "set" ? usableTracks.sets.get(row.set) : usableTracks.folders.get(row.folder.path);
        const holds = row.kind === "folder"
          ? row.folder.path === trackFolder
          : row.set === inSet;
        return {
          row,
          play: plays && !selected && !searching ? { source, startAt: null } : null,
          playing: holds || (chosen && row.kind === "set"),
          innermost: holds && (row.kind === "set" || inSet === undefined),
          tooLarge: !plays && (row.kind === "set" || row.folder.tracks > 0),
          chosen,
          ...tick(searching ? undefined : tracks),
          ...add(searching ? undefined : tracks),
          heading: searching,
        };
      }
      if (row.kind === "file" && row.source) {
        const inFolder = row.source.kind === "folder" || row.source.kind === "topFolder";
        const whole = inFolder ? folders.get(row.group ?? "") : sets.find((set) => set.source === row.source);
        const tooLarge = isTooLargeToPlay(row.file.sizeBytes, limited);
        return {
          row,
          play: !selected && whole && playsWhole(whole, limited)
            ? { source: row.source, startAt: row.file.path }
            : null,
          playing: row === from,
          innermost: false,
          tooLarge,
          chosen: false,
          ...tick(tooLarge ? undefined : [row.file.path]),
          ...add(tooLarge ? undefined : [row.file.path]),
          heading: false,
        };
      }
      return {
        row, play: null, playing: false, innermost: false, tooLarge: false, chosen: false, ticks: null, ticked: false,
        adds: null, listed: false, heading: false,
      };
    });
  }, [files, limited, listed, playing, searching, selected, track, treeRows, usableTracks]);

  const entry = rows.find(({ row }) => row.key === focused)
    ?? rows.find(({ row, playing: plays }) => plays && row.kind === "file")
    ?? rows.find(({ innermost }) => innermost)
    ?? rows[0];
  const entryKey = entry?.row.key ?? null;
  const entryAt = entry ? rows.indexOf(entry) : -1;

  // Only the rows in sight are in the page: a work can have thousands of
  // files. The one in the Tab order stays, so that the focus does.
  const [scroller, setScroller] = useState<HTMLElement | null>(null);
  const [scrollMargin, setScrollMargin] = useState(0);
  useLayoutEffect(() => {
    const tree = treeRef.current;
    const panel = tree?.closest<HTMLElement>(".audio-player-panel") ?? null;
    setScroller(panel);
    if (tree && panel) {
      setScrollMargin(tree.getBoundingClientRect().top - panel.getBoundingClientRect().top + panel.scrollTop);
    }
  }, [selecting]);
  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scroller,
    estimateSize: () => ROW_HEIGHT,
    getItemKey: (index) => rows[index]!.row.key,
    overscan: 12,
    scrollMargin,
    scrollPaddingStart: TAB_BAR_HEIGHT + (selected ? SELECT_ROW_HEIGHT : 0),
    scrollPaddingEnd: selected ? SELECT_BAR_HEIGHT : 8,
    rangeExtractor: (range) => {
      const shown = defaultRangeExtractor(range);
      return entryAt < 0 || shown.includes(entryAt) ? shown : [...shown, entryAt].sort((left, right) => left - right);
    },
  });
  const inSight = virtualizer.getVirtualItems();
  useLengthsInSight(inSight.flatMap(({ index }) => {
    const row = rows[index]?.row;
    return row?.kind === "file" && row.source && !(row.file.path in lengths) ? [row.file.path] : [];
  }), onNeedLengths);

  // It opens where the track is, under its folder.
  const openedRef = useRef(false);
  useLayoutEffect(() => {
    if (openedRef.current || !scroller || !entry) return;
    openedRef.current = true;
    const outer = entry.row.kind === "file" ? outerRow(rows, entryAt) : -1;
    if (entryAt > 0) virtualizer.scrollToIndex(outer < 0 ? entryAt : outer, { align: outer < 0 ? "center" : "start" });
  }, [entry, entryAt, rows, scroller, virtualizer]);

  const focusNextRef = useRef(false);
  // The row with the focus went with its folder when the files were read again.
  useLayoutEffect(() => {
    if (focused === null || entryKey === null || focused === entryKey) return;
    focusNextRef.current ||= document.activeElement === document.body;
    setFocused(null);
  }, [entryKey, focused]);

  // A row to focus may be drawn only after the list has moved to it.
  useLayoutEffect(() => {
    if (!focusNextRef.current) return;
    const row = treeRef.current?.querySelector<HTMLElement>('[role="treeitem"][tabindex="0"]');
    if (!row) return;
    focusNextRef.current = false;
    row.focus({ preventScroll: true });
  });

  const focusRow = (index: number) => {
    const next = rows[index];
    if (!next) return;
    focusNextRef.current = true;
    setFocused(next.row.key);
    virtualizer.scrollToIndex(index);
  };

  enterRef.current = () => focusRow(searching ? rows.findIndex(({ row }) => row.kind === "file") : 0);

  const onKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.ctrlKey || event.altKey || event.metaKey) return;
    const key = (event.target as HTMLElement).closest<HTMLElement>('[role="treeitem"]')?.dataset.key;
    const at = rows.findIndex((shown) => shown.row.key === key);
    const on = rows[at];
    if (!on) return;
    const { row } = on;
    const isOpen = "expanded" in row && !on.heading ? row.expanded : null;
    switch (event.key) {
      case "ArrowDown":
        focusRow(at + 1);
        break;
      case "ArrowUp":
        focusRow(at - 1);
        break;
      case "Home":
        focusRow(0);
        break;
      case "End":
        focusRow(rows.length - 1);
        break;
      case "ArrowRight":
        if (isOpen === false) onExpand(row.key, true);
        else if (isOpen || on.heading) focusRow(at + 1);
        break;
      case "ArrowLeft":
        if (isOpen) onExpand(row.key, false);
        else focusRow(outerRow(rows, at));
        break;
      case "Enter":
      case " ":
        // The row's own buttons take these themselves.
        if ((event.target as HTMLElement).closest("button")) {
          event.stopPropagation();
          return;
        }
        if (on.ticks) onTick(on.ticks, on.ticked !== true);
        else if (on.play) onPlay(on.play.source, on.play.startAt);
        else if (isOpen !== null && !on.tooLarge) onExpand(row.key, !isOpen);
        break;
      default:
        return;
    }
    event.preventDefault();
    event.stopPropagation();
  };

  const actionsRef = useRef({ onExpand, onPlay, onTick, onAdd, setFocused });
  actionsRef.current = { onExpand, onPlay, onTick, onAdd, setFocused };

  return (
    <div
      ref={treeRef}
      role="tree"
      aria-label={t("media.files.title")}
      className={[folds ? "has-carets" : "", searching ? "is-found" : ""].filter(Boolean).join(" ") || undefined}
      style={{ height: virtualizer.getTotalSize() }}
      onKeyDown={onKeyDown}
    >
      {inSight.map(({ index, start }) => {
        const shown = rows[index];
        return shown ? (
          <AudioFilesTreeRow
            key={shown.row.key}
            shown={shown}
            lengthMs={shown.row.kind === "file" ? lengths[shown.row.file.path] ?? null : null}
            top={start - scrollMargin}
            inTabOrder={shown.row.key === entryKey}
            search={search}
            actionsRef={actionsRef}
          />
        ) : null;
      })}
    </div>
  );
}

interface RowActions {
  onExpand: (folder: string, open: boolean) => void;
  onPlay: (source: AudioSource, startAt: string | null) => void;
  onTick: (tracks: string[], on: boolean) => void;
  onAdd: (tracks: string[]) => void;
  setFocused: (key: string) => void;
}

const AudioFilesTreeRow = memo(function AudioFilesTreeRow({
  shown: { row, play, playing, innermost, tooLarge, chosen, ticks, ticked, adds, listed, heading },
  lengthMs,
  top,
  inTabOrder,
  search,
  actionsRef,
}: {
  shown: ShownRow;
  lengthMs: number | null;
  top: number;
  inTabOrder: boolean;
  search: string;
  actionsRef: { readonly current: RowActions };
}) {
  const { t, locale } = usePresentation();
  const place = {
    role: "treeitem",
    "data-key": row.key,
    "aria-level": row.level,
    "aria-posinset": row.position,
    "aria-setsize": row.siblings,
    tabIndex: inTabOrder ? 0 : -1,
    style: { "--level": row.level - 1, top } as CSSProperties,
    onFocus: () => actionsRef.current.setFocused(row.key),
  };
  if (row.kind === "unlisted") {
    const more = pluralText(t, locale, row.count, "media.files.moreOne", "media.files.more");
    return <div {...place} aria-disabled="true" className="is-dimmed"><small>{more}</small></div>;
  }

  const size = (bytes: number | null) => (bytes === null ? null : formatByteSize(bytes, locale));
  const tracks = (count: number) => pluralText(t, locale, count, "media.source.tracksOne", "media.source.tracks");
  const joined = (parts: (string | null)[]) => parts.filter(Boolean).join(" · ");
  let name: string;
  let facts: string | null;
  let detail: string | null = null;
  if (row.kind === "folder") {
    const { folder } = row;
    const all = pluralText(t, locale, folder.files, "media.files.filesOne", "media.files.files");
    name = row.name;
    facts = folder.tracks > 0
      ? joined([tracks(folder.tracks), folder.lossless ? size(folder.sizeBytes) : null])
      : all;
    detail = joined([
      folder.audio > 0 ? pluralText(t, locale, folder.audio, "media.files.audioOne", "media.files.audio") : null,
      all,
      size(folder.totalBytes),
    ]);
  } else if (row.kind === "set") {
    name = audioSetName(row.set, t);
    facts = joined([tracks(row.set.tracks.length), row.set.lossless ? size(row.set.sizeBytes) : null]);
    detail = size(row.set.sizeBytes);
  } else {
    name = row.name;
    facts = row.source
      ? lengthMs === null ? null : formatPlaybackTime(lengthMs / 1_000)
      : size(row.file.sizeBytes);
    detail = row.source ? size(row.file.sizeBytes) : null;
  }
  if (tooLarge) facts = t("media.files.tooLarge");

  const group = row.kind !== "file";
  const Icon = row.kind === "folder"
    ? row.expanded ? FolderOpen : Folder
    : row.kind === "set" ? ListMusic
    : playing ? Play : FILE_ICONS[row.file.kind];
  const number = row.kind === "file" && !playing ? row.number : null;
  const now = playing && (innermost || !group) ? t("media.files.playing") : null;
  const isOpen = group && !heading ? row.expanded : null;
  const hasAudio = row.kind === "set" || (row.kind === "folder" ? row.folder.audio > 0 : row.source !== null);
  const usable = play !== null || ticks !== null;
  const addLabel = listed ? t("media.list.alreadyAll") : t("media.list.addNamed", { name });
  const playLabel = t("media.files.play", { name });
  return (
    <div
      {...place}
      aria-expanded={(group ? row.expanded : null) ?? undefined}
      aria-current={playing ? "true" : undefined}
      aria-checked={ticks ? ticked : undefined}
      aria-disabled={!usable && !group ? "true" : undefined}
      aria-label={[name, now, facts].filter(Boolean).join(", ")}
      className={[
        group ? "is-folder" : "is-file",
        playing ? "is-playing" : "",
        !hasAudio || tooLarge ? "is-dimmed" : "",
        usable || isOpen !== null ? "is-usable" : "",
      ].filter(Boolean).join(" ")}
      onClick={() => {
        if (isOpen !== null) actionsRef.current.onExpand(row.key, !isOpen);
        else if (ticks) actionsRef.current.onTick(ticks, ticked !== true);
        else if (play && !chosen) actionsRef.current.onPlay(play.source, play.startAt);
      }}
    >
      {isOpen === null ? null : <ChevronRight aria-hidden="true" className="audio-files-caret" />}
      {ticks ? (
        <input
          ref={(box) => {
            if (box) box.indeterminate = ticked === "mixed";
          }}
          type="checkbox"
          tabIndex={-1}
          aria-label={name}
          checked={ticked === true}
          onClick={(event) => event.stopPropagation()}
          onChange={() => actionsRef.current.onTick(ticks, ticked !== true)}
        />
      ) : null}
      {number === null
        ? <Icon aria-hidden="true" />
        : <span className="audio-files-number">{String(number).padStart(2, "0")}</span>}
      <MiddleCutName name={name} detail={detail} mark={row.kind === "set" ? null : findInName(name, search)} />
      {facts ? <small>{facts}</small> : null}
      {group && now ? <em>{now}</em> : null}
      {adds ? (
        <button
          type="button"
          className={listed ? "audio-files-add is-listed" : "audio-files-add"}
          tabIndex={inTabOrder ? 0 : -1}
          aria-label={addLabel}
          title={addLabel}
          onClick={(event) => {
            event.stopPropagation();
            actionsRef.current.onAdd(adds);
          }}
        >
          {listed ? <Check aria-hidden="true" /> : <Plus aria-hidden="true" />}
        </button>
      ) : null}
      {group && play && !chosen ? (
        <button
          type="button"
          tabIndex={-1}
          aria-label={playLabel}
          title={playLabel}
          onClick={(event) => {
            event.stopPropagation();
            // The button goes once its folder plays.
            event.currentTarget.parentElement?.focus({ preventScroll: true });
            actionsRef.current.onPlay(play.source, null);
          }}
        >
          <Play aria-hidden="true" />
        </button>
      ) : null}
    </div>
  );
});
