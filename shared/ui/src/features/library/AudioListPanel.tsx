import { GripVertical, X } from "lucide-react";
import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
  type RefObject,
} from "react";

import { basename } from "../../basename";
import { usePresentation } from "../../preferences/PresentationProvider";
import { listFolderName, movedInList } from "./audioList";
import { formatPlaybackTime } from "./audioPlayer";
import { findInName } from "./audioSearch";
import type { AudioLengths } from "./audioTracks";
import { CutName, MiddleCutName } from "./MiddleCutName";
import type { AudioListEntry } from "./types";
import { useLengthsInSight } from "./useLengthsInSight";
import { useListReorder } from "./useListReorder";

/** As `audio-player.css` has them. */
const ROW_HEIGHT = 46;
const TAB_BAR_HEIGHT = 40;

/**
 * The player's own list of a work's tracks (ADR 0117), in the order he gives
 * it: a row moves by its handle, with the mouse or the arrow keys. While
 * tracks are searched for it has those found, which stay where they are.
 */
export function AudioListPanel({
  list,
  root,
  lengths,
  track,
  search,
  found,
  enterRef,
  onPlay,
  onChange,
  onNeedLengths,
}: {
  list: AudioListEntry[];
  /** The folder all of the work is in, left out of the names. */
  root: string;
  lengths: AudioLengths;
  /** The track that plays, where the list does. */
  track: string | null;
  /** What is searched for, to mark it. */
  search: string;
  /** The tracks found; null without a search. */
  found: ReadonlySet<string> | null;
  /** Set to what moves the focus to the first track. */
  enterRef: RefObject<(() => void) | null>;
  onPlay: (path: string) => void;
  onChange: (paths: string[]) => void;
  onNeedLengths: (paths: string[]) => void;
}) {
  const { t } = usePresentation();
  const listRef = useRef<HTMLDivElement>(null);
  const [said, setSaid] = useState("");
  const focusRef = useRef<{ path: string; part: "handle" | "remove" } | null>(null);
  const paths = list.map((entry) => entry.path);
  const shown = list.flatMap((entry, at) => (!found || found.has(entry.path) ? [{ entry, at }] : []));
  enterRef.current = () => listRef.current?.querySelector<HTMLElement>(".audio-list-track:not(:disabled)")?.focus();

  const move = (from: number, to: number) => {
    const path = paths[from];
    if (path === undefined || to < 0 || to >= paths.length || to === from) return;
    onChange(movedInList(paths, from, to));
    setSaid(t("media.list.moved", { name: basename(path), position: to + 1, count: paths.length }));
  };
  const reorder = useListReorder({ count: list.length, rowHeight: ROW_HEIGHT, covered: TAB_BAR_HEIGHT, onMove: move });
  const remove = (at: number) => {
    const place = shown.findIndex((row) => row.at === at);
    const next = shown[place + 1] ?? shown[place - 1];
    if (next) focusRef.current = { path: next.entry.path, part: "remove" };
    onChange(paths.filter((_, other) => other !== at));
  };

  // A row loses the focus when it changes its place.
  useLayoutEffect(() => {
    const wanted = focusRef.current;
    if (!wanted) return;
    focusRef.current = null;
    const row = [...listRef.current?.children ?? []].find((child) => (child as HTMLElement).dataset.path === wanted.path);
    const target = row?.querySelector<HTMLElement>(`[data-part="${wanted.part}"]`);
    target?.focus({ preventScroll: true });
    row?.scrollIntoView?.({ block: "nearest" });
  });

  const [sight, setSight] = useState({ from: 0, to: 0 });
  const count = shown.length;
  useEffect(() => {
    const element = listRef.current;
    const panel = element?.closest<HTMLElement>(".audio-player-panel");
    if (!element || !panel) return undefined;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const measure = () => {
      const top = panel.getBoundingClientRect().top - element.getBoundingClientRect().top;
      setSight({
        from: Math.max(0, Math.floor(top / ROW_HEIGHT)),
        to: Math.ceil((top + panel.clientHeight) / ROW_HEIGHT),
      });
    };
    const later = () => {
      clearTimeout(timer);
      timer = setTimeout(measure, 100);
    };
    measure();
    panel.addEventListener("scroll", later, { passive: true });
    window.addEventListener("resize", later);
    return () => {
      clearTimeout(timer);
      panel.removeEventListener("scroll", later);
      window.removeEventListener("resize", later);
    };
  }, [count]);
  useLengthsInSight(
    shown.slice(sight.from, sight.to).flatMap(({ entry }) => (entry.missing || entry.path in lengths ? [] : [entry.path])),
    onNeedLengths,
  );

  const actionsRef = useRef({ move, remove, onPlay, hold: reorder.onPointerDown });
  actionsRef.current = { move, remove, onPlay, hold: reorder.onPointerDown };
  const step = useCallback((at: number, path: string, by: -1 | 1) => {
    focusRef.current = { path, part: "handle" };
    actionsRef.current.move(at, at + by);
  }, []);

  const { moving } = reorder;
  return (
    <>
      <div
        ref={listRef}
        role="list"
        className={`audio-list${moving ? " is-moving" : ""}`}
        aria-label={t("media.list.title")}
        {...reorder.listeners}
      >
        {shown.map(({ entry, at }) => (
          <AudioListRow
            key={entry.path}
            entry={entry}
            at={at}
            folder={listFolderName(entry.path, root)}
            lengthMs={lengths[entry.path] ?? null}
            playing={entry.path === track}
            search={search}
            moves={found === null}
            held={moving?.from === at}
            shift={moving === null || moving.from === at ? 0
              : at > moving.from && at <= moving.to ? -1
              : at < moving.from && at >= moving.to ? 1
              : 0}
            actionsRef={actionsRef}
            onStep={step}
          />
        ))}
      </div>
      <span className="audio-list-said" aria-live="polite">{said}</span>
    </>
  );
}

interface RowActions {
  onPlay: (path: string) => void;
  remove: (at: number) => void;
  hold: (event: ReactPointerEvent<HTMLElement>, at: number) => void;
}

const AudioListRow = memo(function AudioListRow({
  entry: { path, missing },
  at,
  folder,
  lengthMs,
  playing,
  search,
  moves,
  held,
  shift,
  actionsRef,
  onStep,
}: {
  entry: AudioListEntry;
  at: number;
  folder: string;
  lengthMs: number | null;
  playing: boolean;
  search: string;
  /** Whether it can be put elsewhere: not among rows of which some are out of sight. */
  moves: boolean;
  held: boolean;
  /** How many rows it makes way for the one held. */
  shift: -1 | 0 | 1;
  actionsRef: { readonly current: RowActions };
  onStep: (at: number, path: string, by: -1 | 1) => void;
}) {
  const { t } = usePresentation();
  const name = basename(path);
  const moveLabel = t("media.list.move", { name });
  const removeLabel = t("media.list.remove", { name });
  const inFolder = findInName(folder, search);
  const length = lengthMs === null ? null : formatPlaybackTime(lengthMs / 1_000);
  return (
    <div
      role="listitem"
      data-path={path}
      className={[playing ? "is-playing" : "", missing ? "is-dimmed" : "", held ? "is-held" : ""].filter(Boolean).join(" ")}
      style={held || shift === 0 ? undefined : { transform: `translateY(${shift * ROW_HEIGHT}px)` }}
    >
      {moves ? (
        <button
          type="button"
          data-part="handle"
          className="audio-list-handle"
          aria-label={moveLabel}
          aria-keyshortcuts="ArrowUp ArrowDown"
          title={moveLabel}
          onPointerDown={(event) => actionsRef.current.hold(event, at)}
          onKeyDown={(event) => {
            if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
            event.preventDefault();
            event.stopPropagation();
            onStep(at, path, event.key === "ArrowUp" ? -1 : 1);
          }}
        >
          <GripVertical aria-hidden="true" />
        </button>
      ) : null}
      <button
        type="button"
        className="audio-list-track"
        disabled={missing}
        aria-current={playing ? "true" : undefined}
        onClick={() => actionsRef.current.onPlay(path)}
      >
        <MiddleCutName name={name} mark={findInName(name, search)} />
        {folder ? <small>{inFolder ? <CutName name={folder} mark={inFolder} /> : folder}</small> : null}
      </button>
      <span className="audio-list-length">{missing ? t("media.list.missing") : length}</span>
      <button
        type="button"
        data-part="remove"
        className="audio-list-remove"
        aria-label={removeLabel}
        title={removeLabel}
        onClick={() => actionsRef.current.remove(at)}
      >
        <X aria-hidden="true" />
      </button>
    </div>
  );
});
