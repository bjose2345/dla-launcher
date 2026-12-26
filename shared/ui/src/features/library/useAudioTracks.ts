import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { canPlayAudio, openedAround, withFolder } from "./audioFiles";
import { withPaths } from "./audioList";
import {
  LENGTHS_AT_ONCE,
  NO_LENGTHS,
  type AudioLengths,
  type AudioTracks,
  type AudioTracksActions,
  type AudioTracksView,
} from "./audioTracks";
import { useMediaPlayback } from "./MediaPlaybackProvider";
import type { AudioListEntry, AudioSource, LibraryGateway, MediaSessionItem } from "./types";

export type AudioTracksGateway = Pick<
  LibraryGateway,
  "readAudioSource" | "readAudioFiles" | "readAudioList" | "saveAudioList" | "readAudioLengths" | "audioDelivery"
>;

function unavailable(): Promise<never> {
  return Promise.reject(new Error("unavailable"));
}

/**
 * A work's files, what of them plays and the player's own list, for the
 * Tracks tab (ADR 0117); null for what is no work whose files can be listed.
 * The view and what is open in it last while the work plays.
 */
export function useAudioTracks(
  gateway: AudioTracksGateway,
  installationId: string | null,
  playerId: string | null,
  item: MediaSessionItem | null,
  /** Whether the Tracks tab is in front. */
  shown: boolean,
): { tracks: AudioTracks | null; actions: AudioTracksActions } {
  const queryClient = useQueryClient();
  const { openAudioSource, changeTracks } = useMediaPlayback();
  const readable = installationId !== null
    && Boolean(gateway.readAudioSource && gateway.readAudioFiles && gateway.readAudioList && gateway.saveAudioList);
  const work = installationId ?? "";
  const options = { refetchOnWindowFocus: false, retry: false } as const;
  const { data: playing } = useQuery({
    ...options,
    queryKey: ["library", "audio-source", work, playerId ?? ""],
    queryFn: () => gateway.readAudioSource?.(work) ?? unavailable(),
    enabled: readable,
  });
  const filesQuery = useQuery({
    ...options,
    queryKey: ["library", "audio-files", work],
    queryFn: () => gateway.readAudioFiles?.(work) ?? unavailable(),
    enabled: readable && shown,
    staleTime: 0,
  });
  const listQuery = useQuery({
    ...options,
    queryKey: ["library", "audio-list", work],
    queryFn: () => gateway.readAudioList?.(work) ?? unavailable(),
    enabled: readable && shown,
    staleTime: 0,
  });
  const files = filesQuery.data ?? null;
  // A change shows at once, before it is saved: a row let go of stays there.
  const [unsaved, setUnsaved] = useState<{ work: string; list: AudioListEntry[] } | null>(null);
  const list = unsaved?.work === work ? unsaved.list : listQuery.data ?? null;
  const filesFailed = filesQuery.isError && !files;
  const listFailed = listQuery.isError && !list;
  const limited = (gateway.audioDelivery ?? "blob") !== "stream";
  const track = item?.relativePath ?? null;

  const [kept, setKept] = useState<{
    playerId: string | null;
    view: AudioTracksView | null;
    expanded: string[] | null;
  }>({ playerId: null, view: null, expanded: null });
  if (kept.playerId !== playerId) setKept({ playerId, view: null, expanded: null });
  // Until the listener opens or closes a folder, the way to the track that
  // played first stays open.
  const firstRef = useRef<{ playerId: string | null; track: string } | null>(null);
  if (track !== null && firstRef.current?.playerId !== playerId) firstRef.current = { playerId, track };
  const first = firstRef.current?.playerId === playerId ? firstRef.current.track : null;
  const opened = useMemo(() => (files ? openedAround(files, first) : []), [files, first]);
  const expanded = kept.expanded ?? opened;
  const view = kept.view ?? (playing?.kind === "list" ? "list" : "files");

  const change = useCallback((next: { view?: AudioTracksView; expanded?: string[] }) => {
    setKept((current) => (current.playerId === playerId ? { ...current, ...next } : current));
  }, [playerId]);
  const show = useCallback((next: AudioTracksView) => change({ view: next }), [change]);
  const expandedRef = useRef(expanded);
  expandedRef.current = expanded;
  const expand = useCallback((folder: string, open: boolean) => {
    expandedRef.current = withFolder(expandedRef.current, { folder, open });
    change({ expanded: expandedRef.current });
  }, [change]);

  const lengths = useAudioLengths(gateway, readable ? installationId : null);

  const play = useCallback((source: AudioSource, startAt: string | null = null) => {
    if (!readable || !canPlayAudio({ files, list, limited }, source, startAt)) return;
    void openAudioSource(source, startAt).then((started) => {
      if (started) {
        queryClient.setQueryData<AudioSource>(["library", "audio-source", work, playerId ?? ""], source);
      } else {
        void queryClient.invalidateQueries({ queryKey: ["library", "audio-files", work] });
        void queryClient.invalidateQueries({ queryKey: ["library", "audio-list", work] });
      }
      void queryClient.invalidateQueries({ queryKey: ["library", "audio-source", work] });
    });
  }, [files, limited, list, openAudioSource, playerId, queryClient, readable, work]);

  const nowRef = useRef({ item, playing, list, changeTracks, openAudioSource });
  nowRef.current = { item, playing, list, changeTracks, openAudioSource };
  const savesRef = useRef<Promise<void>>(Promise.resolve());
  const latestRef = useRef({ work: "", number: 0 });
  const saveList = useCallback((paths: string[]) => {
    const { list: before } = nowRef.current;
    if (!readable || !before) return;
    const queryKey = ["library", "audio-list", work];
    const number = latestRef.current.number + 1;
    latestRef.current = { work, number };
    const isLatest = () => latestRef.current.work !== work || latestRef.current.number === number;
    const settle = () => setUnsaved((current) => (current?.work === work && isLatest() ? null : current));
    setUnsaved({ work, list: withPaths(before, paths) });
    savesRef.current = savesRef.current.then(async () => {
      // Each save is the whole list, so only the last of a row counts.
      if (!isLatest()) return;
      const at = nowRef.current.item;
      const saved = await (gateway.saveAudioList?.(work, paths, at?.relativePath ?? null) ?? unavailable());
      if (!isLatest()) return;
      await queryClient.cancelQueries({ queryKey });
      queryClient.setQueryData(queryKey, saved.list);
      settle();
      const now = nowRef.current;
      if (now.item?.installationId !== work) return;
      if (saved.session) {
        now.changeTracks(saved.session, at && !paths.includes(at.relativePath) ? at.ordinal : null);
      } else if (now.playing?.kind === "list" && saved.list.some((entry) => !entry.missing)) {
        // The list was heard to its end: the player gets the new one.
        await now.openAudioSource({ kind: "list" }, null, false);
      }
      void queryClient.invalidateQueries({ queryKey: ["library", "media", "items", work] });
      void queryClient.invalidateQueries({ queryKey: ["library", "audio-source", work] });
    }).catch(() => {
      settle();
      void queryClient.invalidateQueries({ queryKey });
    });
  }, [gateway, queryClient, readable, work]);

  const tracks = useMemo<AudioTracks | null>(() => (readable && playing ? {
    state: { playing, view, expanded, limited, failed: { files: filesFailed, list: listFailed } },
    files,
    list,
    lengths: lengths.lengths,
  } : null), [
    expanded, files, filesFailed, lengths.lengths, limited, list, listFailed, playing, readable, view,
  ]);
  const actions = useMemo<AudioTracksActions>(
    () => ({ show, expand, play, saveList, needLengths: lengths.need }),
    [expand, lengths.need, play, saveList, show],
  );
  return { tracks, actions };
}

/** Reads lengths a screen at a time, the last asked for first: scrolling on makes older ones unneeded. */
function useAudioLengths(gateway: AudioTracksGateway, installationId: string | null) {
  const [read, setRead] = useState<{ installationId: string | null; lengths: AudioLengths }>({
    installationId: null, lengths: NO_LENGTHS,
  });
  const askedRef = useRef<{ installationId: string | null; paths: Set<string> }>({ installationId: null, paths: new Set() });
  const waitingRef = useRef<string[] | null>(null);
  const readingRef = useRef(false);
  useEffect(() => {
    waitingRef.current = null;
    askedRef.current = { installationId, paths: new Set() };
  }, [installationId]);

  const need = useCallback((paths: string[]) => {
    if (installationId === null || !gateway.readAudioLengths) return;
    waitingRef.current = paths;
    if (readingRef.current) return;
    readingRef.current = true;
    void (async () => {
      while (waitingRef.current) {
        const asked = askedRef.current;
        const next = waitingRef.current.filter((path) => !asked.paths.has(path)).slice(0, LENGTHS_AT_ONCE);
        if (next.length === 0 || asked.installationId === null) break;
        for (const path of next) asked.paths.add(path);
        const found = await (gateway.readAudioLengths?.(asked.installationId, next) ?? unavailable())
          .catch(() => next.map(() => null));
        if (askedRef.current !== asked) continue;
        setRead((current) => ({
          installationId: asked.installationId,
          lengths: {
            ...(current.installationId === asked.installationId ? current.lengths : NO_LENGTHS),
            ...Object.fromEntries(next.map((path, at) => [path, found[at] ?? null])),
          },
        }));
      }
      readingRef.current = false;
    })();
  }, [gateway, installationId]);
  return { lengths: read.installationId === installationId ? read.lengths : NO_LENGTHS, need };
}
