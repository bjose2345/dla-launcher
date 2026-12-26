import { ListPlus, Pause, Play, Plus, Search, X } from "lucide-react";
import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";

import { pluralText } from "../../i18n/pluralText";
import { usePresentation } from "../../preferences/PresentationProvider";
import { AudioFilesTree } from "./AudioFilesTree";
import { audioInTreeOrder } from "./audioFiles";
import { addedToList } from "./audioList";
import { AudioListPanel } from "./AudioListPanel";
import { AudioSelectToggle } from "./AudioSelectToggle";
import { searchKey, tracksFound } from "./audioSearch";
import { isTooLargeToPlay } from "./audioSource";
import { AUDIO_TRACKS_VIEWS, type AudioTracks, type AudioTracksActions, type AudioTracksView } from "./audioTracks";
import { useDrawerPlayback } from "./drawerPlayback";
import { mediaItemName } from "./mediaSession";
import type { MediaSessionItem } from "./types";

const NO_TICKS: ReadonlySet<string> = new Set();
const NOTE_MS = 3_000;

/**
 * The Tracks tab: a work's files and the player's own list as two tabs (ADR
 * 0117), or what plays as a plain list where the files cannot be listed.
 */
export function AudioTracksPanel({
  items,
  item,
  current,
  tracks,
  actions,
}: {
  items: MediaSessionItem[];
  item: MediaSessionItem | null;
  /** Whether the player plays this work, so a track can be picked. */
  current: boolean;
  tracks: AudioTracks | null;
  actions?: AudioTracksActions;
}) {
  return tracks && actions && current
    ? <WorkTracks items={items} item={item} tracks={tracks} actions={actions} />
    : <PlayingTracks items={items} item={item} current={current} />;
}

function WorkTracks({
  items,
  item,
  tracks: { state, files, list, lengths },
  actions,
}: {
  items: MediaSessionItem[];
  item: MediaSessionItem | null;
  tracks: AudioTracks;
  actions: AudioTracksActions;
}) {
  const { t, locale } = usePresentation();
  const id = useId();
  const { view, playing, limited, failed } = state;
  const [ticks, setTicks] = useState<ReadonlySet<string> | null>(null);
  /** What was added, numbered so that the same words are said again. */
  const [added, setAdded] = useState({ text: "", number: 0 });
  const [cleared, setCleared] = useState<string[] | null>(null);
  const tabName = (value: AudioTracksView) => (value === "files" ? t("media.files.title") : t("media.list.title"));
  const tabId = (value: AudioTracksView) => `${id}-${value}`;
  const track = item?.relativePath ?? null;
  const listed = list?.length ?? 0;
  const selecting = view === "files" && files !== null ? ticks : null;
  /** What is typed in the field; null while the tabs are there. */
  const [typed, setTyped] = useState<string | null>(null);
  const searchable = view === "files" ? files !== null : listed > 0;
  const finding = searchable ? typed : null;
  const key = searchKey(finding ?? "").trim();
  const found = useMemo(() => {
    if (key === "") return null;
    const paths = view === "list"
      ? (list ?? []).map((entry) => entry.path)
      : (files?.files ?? []).flatMap((file) => (file.kind === "audio" ? [file.path] : []));
    return tracksFound(paths, files?.root ?? "", key);
  }, [files, key, list, view]);
  const enterRef = useRef<(() => void) | null>(null);
  useEffect(() => {
    if (!searchable) setTyped(null);
  }, [searchable]);

  // What is found starts at the top, and the place before is there again after.
  const rootRef = useRef<HTMLDivElement>(null);
  const placeRef = useRef<number | null>(null);
  useLayoutEffect(() => {
    const panel = rootRef.current?.closest(".audio-player-panel");
    if (!panel) return;
    if (key !== "") {
      placeRef.current ??= panel.scrollTop;
      panel.scrollTop = 0;
    } else if (placeRef.current !== null) {
      panel.scrollTop = placeRef.current;
      placeRef.current = null;
    }
  }, [key]);
  const closedRef = useRef(false);
  const closeSearch = () => {
    closedRef.current = true;
    setTyped(null);
  };
  useLayoutEffect(() => {
    if (!closedRef.current || typed !== null) return;
    closedRef.current = false;
    document.getElementById(`${id}-find`)?.focus();
  }, [id, typed]);

  const selectNextRef = useRef(false);
  useEffect(() => {
    const selects = selectNextRef.current;
    selectNextRef.current = false;
    setTicks(selects ? NO_TICKS : null);
    setTyped(null);
    setAdded((before) => ({ ...before, text: "" }));
    setCleared(null);
    if (selects) document.getElementById(`${id}-files`)?.focus();
  }, [id, view]);
  useEffect(() => {
    if (added.text === "") return undefined;
    const timer = setTimeout(() => setAdded((before) => ({ ...before, text: "" })), NOTE_MS);
    return () => clearTimeout(timer);
  }, [added]);
  // The last row went with the focus in it; "Undo" takes it by itself.
  const listedRef = useRef(listed);
  useEffect(() => {
    if (listed > 0) setCleared(null);
    else if (listedRef.current > 0 && document.activeElement === document.body) {
      document.getElementById(`${id}-list`)?.focus();
    }
    listedRef.current = listed;
  }, [id, listed]);

  const usable = useMemo(() => {
    if (!files) return [];
    const sizes = new Map(files.files.map((file) => [file.path, file.sizeBytes]));
    return audioInTreeOrder(files).filter((path) => !isTooLargeToPlay(sizes.get(path) ?? null, limited));
  }, [files, limited]);
  const picked = selecting ? usable.filter((path) => selecting.has(path)) : [];
  const inSight = found ? usable.filter((path) => found.has(path)) : usable;
  const pickedInSight = selecting ? inSight.filter((path) => selecting.has(path)).length : 0;
  const allPicked = pickedInSight > 0 && pickedInSight === inSight.length;

  const onTabKey = (event: ReactKeyboardEvent<HTMLButtonElement>) => {
    const next = event.key === "Home" ? "files"
      : event.key === "End" ? "list"
      : event.key === "ArrowLeft" || event.key === "ArrowRight" ? (view === "files" ? "list" : "files")
      : null;
    if (!next) return;
    event.preventDefault();
    event.stopPropagation();
    actions.show(next);
    document.getElementById(tabId(next))?.focus();
  };

  const say = (text: string) => setAdded((before) => ({ text, number: before.number + 1 }));
  const tick = (paths: string[], on: boolean) => {
    say("");
    setTicks((before) => {
      const after = new Set(before);
      for (const path of paths) {
        if (on) after.add(path);
        else after.delete(path);
      }
      return after;
    });
  };
  const listedPaths = useMemo(() => (list ? new Set(list.map((entry) => entry.path)) : null), [list]);
  // In the drawer's own window the list comes back a moment after it was
  // changed, and a second row added before that must not undo the first.
  const pathsRef = useRef<string[]>([]);
  useEffect(() => {
    pathsRef.current = (list ?? []).map((entry) => entry.path);
  }, [list]);
  /** Adds tracks to the list and says what became of them. */
  const addToList = (paths: string[]): string => {
    const before = pathsRef.current;
    const after = addedToList(before, paths);
    const count = after.length - before.length;
    const already = paths.length - count;
    if (count === 0) return t("media.list.alreadyAll");
    pathsRef.current = after;
    actions.saveList(after);
    return [
      pluralText(t, locale, count, "media.list.addedOne", "media.list.added"),
      already > 0 ? pluralText(t, locale, already, "media.list.alreadyOne", "media.list.already") : null,
    ].filter(Boolean).join(" · ");
  };

  const listPlays = playing.kind === "list";
  const canPlayList = !listPlays && list?.some((entry) => !entry.missing) === true;
  const playListLabel = t("media.files.play", { name: t("media.list.title") });

  return (
    <div
      ref={rootRef}
      className="audio-tracks"
      onKeyDown={(event) => {
        if (event.key !== "Escape" || finding === null || event.defaultPrevented || event.nativeEvent.isComposing) return;
        event.preventDefault();
        event.stopPropagation();
        closeSearch();
      }}
    >
      <div className="audio-tracks-head">
        {finding === null ? (
          <div className="audio-tracks-bar">
            <div role="tablist" aria-label={t("media.tracks")}>
              {AUDIO_TRACKS_VIEWS.map((value) => (
                <button
                  key={value}
                  type="button"
                  role="tab"
                  id={tabId(value)}
                  aria-controls={`${id}-panel`}
                  aria-selected={view === value}
                  tabIndex={view === value ? 0 : -1}
                  onClick={() => actions.show(value)}
                  onKeyDown={onTabKey}
                >
                  <span>{tabName(value)}</span>
                  {value === "list" && listed > 0 ? <>{" "}<span>· {listed.toLocaleString(locale)}</span></> : null}
                </button>
              ))}
            </div>
            <div className="audio-tracks-tools">
              {view === "files" || listed > 0 ? (
                <button
                  type="button"
                  id={`${id}-find`}
                  className="is-icon"
                  disabled={!searchable}
                  aria-label={t("media.find.title")}
                  title={t("media.find.title")}
                  onClick={() => setTyped("")}
                >
                  <Search aria-hidden="true" />
                </button>
              ) : null}
              {view === "files" ? (
                <AudioSelectToggle
                  selecting={selecting !== null}
                  disabled={usable.length === 0}
                  onChange={(on) => {
                    setTicks(on ? NO_TICKS : null);
                    say("");
                  }}
                />
              ) : (
                <>
                  {canPlayList ? (
                    <button
                      type="button"
                      className="is-icon"
                      aria-label={playListLabel}
                      title={playListLabel}
                      onClick={() => actions.play({ kind: "list" })}
                    >
                      <Play aria-hidden="true" />
                    </button>
                  ) : null}
                  {cleared && listed === 0 ? (
                    <button type="button" autoFocus onClick={() => actions.saveList(cleared)}>{t("library.manage.undo")}</button>
                  ) : listed > 0 ? (
                    <button
                      type="button"
                      onClick={() => {
                        setCleared((list ?? []).map((entry) => entry.path));
                        actions.saveList([]);
                      }}
                    >
                      {t("media.list.clear")}
                    </button>
                  ) : null}
                </>
              )}
            </div>
          </div>
        ) : (
          <div className="audio-tracks-bar">
            <label className="audio-tracks-find">
              <Search aria-hidden="true" />
              <input
                type="search"
                autoFocus
                autoComplete="off"
                spellCheck={false}
                placeholder={t("media.find.title")}
                aria-label={t("media.find.title")}
                value={finding}
                onChange={(event) => setTyped(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key !== "ArrowDown" || event.nativeEvent.isComposing) return;
                  event.preventDefault();
                  enterRef.current?.();
                }}
              />
            </label>
            <button
              type="button"
              className="is-icon"
              aria-label={t("search.close")}
              title={t("search.close")}
              onClick={closeSearch}
            >
              <X aria-hidden="true" />
            </button>
          </div>
        )}
        {selecting ? (
          <div className="audio-select-row" role="group" aria-label={t("media.select.start")}>
            <label>
              <input
                ref={(box) => {
                  if (box) box.indeterminate = pickedInSight > 0 && !allPicked;
                }}
                type="checkbox"
                checked={allPicked}
                disabled={inSight.length === 0}
                onChange={() => tick(inSight, !allPicked)}
              />
              <span>{t("media.select.all")}</span>
            </label>
            <span role="status" className={added.text ? "is-note" : undefined}>
              {added.text || (picked.length === 0
                ? null
                : pluralText(t, locale, picked.length, "media.select.countOne", "media.select.count"))}
            </span>
          </div>
        ) : null}
      </div>
      <div
        role="tabpanel"
        id={`${id}-panel`}
        aria-labelledby={finding === null ? tabId(view) : undefined}
        aria-label={finding === null ? undefined : tabName(view)}
        className={view === "files" ? "audio-files" : undefined}
      >
        {view === "files" ? (
          files ? (
            <>
              <AudioFilesTree
                files={files}
                state={state}
                lengths={lengths}
                track={track}
                selected={selecting}
                listed={listedPaths}
                onExpand={actions.expand}
                onPlay={actions.play}
                onTick={tick}
                search={key}
                found={found}
                enterRef={enterRef}
                onAdd={(paths) => say(addToList(paths))}
                onNeedLengths={actions.needLengths}
              />
              {found?.size === 0 ? <p className="audio-tracks-text" role="status">{t("media.find.none")}</p> : null}
              {files.complete ? null : <p className="audio-tracks-text">{t("media.files.incomplete")}</p>}
            </>
          ) : failed.files ? (
            <>
              <p className="audio-tracks-text" role="alert">{t("media.files.failed")}</p>
              <PlayingTracks items={items} item={item} current />
            </>
          ) : <p className="audio-tracks-text is-late" role="status">{t("media.files.reading")}</p>
        ) : list && found?.size === 0 ? (
          <p className="audio-tracks-text" role="status">{t("media.find.none")}</p>
        ) : list && listed > 0 ? (
          <AudioListPanel
            list={list}
            root={files?.root ?? ""}
            lengths={lengths}
            track={listPlays ? track : null}
            search={key}
            found={found}
            enterRef={enterRef}
            onPlay={(path) => actions.play({ kind: "list" }, path)}
            onChange={actions.saveList}
            onNeedLengths={actions.needLengths}
          />
        ) : list ? (
          <div className="audio-list-empty">
            <ListPlus aria-hidden="true" />
            <strong>{t("media.list.empty")}</strong>
            <p>{t("media.list.emptyHelp")}</p>
            <button
              type="button"
              onClick={() => {
                selectNextRef.current = true;
                actions.show("files");
              }}
            >
              <Plus aria-hidden="true" />
              {t("media.list.addTracks")}
            </button>
          </div>
        ) : failed.list ? (
          <p className="audio-tracks-text" role="alert">{t("media.list.failed")}</p>
        ) : null}
      </div>
      {selecting ? (
        <div className="audio-select-bar">
          <button
            type="button"
            disabled={picked.length === 0}
            onClick={() => {
              actions.play({ kind: "picked", of: picked });
              setTicks(null);
            }}
          >
            <Play aria-hidden="true" />{t("media.select.playNow")}
          </button>
          <button
            type="button"
            disabled={picked.length === 0 || list === null}
            onClick={() => {
              say(addToList(picked));
              setTicks(NO_TICKS);
            }}
          >
            <ListPlus aria-hidden="true" />{t("media.list.add")}
          </button>
        </div>
      ) : (
        <div className="audio-tracks-note" role="status">
          {added.text ? <span key={added.number}>{added.text}</span> : null}
        </div>
      )}
    </div>
  );
}

/** What plays, in order. */
function PlayingTracks({
  items,
  item,
  current,
}: {
  items: MediaSessionItem[];
  item: MediaSessionItem | null;
  current: boolean;
}) {
  const { t } = usePresentation();
  const playing = useDrawerPlayback((playback) => playback.playing);
  const selectOrdinal = useDrawerPlayback((playback) => playback.selectOrdinal);
  return (
    <ol>
      {items.map((entry, position) => {
        const active = item?.ordinal === entry.ordinal;
        return (
          <li key={entry.ordinal}>
            <button
              className={active ? "is-active" : undefined}
              type="button"
              aria-current={active ? "true" : undefined}
              disabled={!current}
              onClick={() => selectOrdinal(entry.ordinal)}
            >
              <span>{String(position + 1).padStart(2, "0")}</span>
              <strong title={mediaItemName(entry)}>{mediaItemName(entry)}</strong>
              {active && playing
                ? <i aria-label={t("media.nowPlaying")}><Pause aria-hidden="true" /></i>
                : null}
            </button>
          </li>
        );
      })}
    </ol>
  );
}
