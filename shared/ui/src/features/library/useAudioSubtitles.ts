import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  activeCueIndex,
  chooseSubtitles,
  readAudioSubtitleSetting,
  writeAudioSubtitleSetting,
  type AudioSubtitleSetting,
  type CueTime,
  type JapaneseScript,
  type SubtitleChoice,
} from "./audioSubtitles";
import type {
  AudioSubtitlePack,
  AudioSubtitlePackFetch,
  AudioSubtitles,
  CorrectionsAnswer,
  LibraryGateway,
  MadeSubtitlesView,
  SubtitleLineChange,
  SubtitleWord,
} from "./types";

type SubtitleGateway = Pick<LibraryGateway, "readAudioSubtitles">;

const NONE: AudioSubtitles = { tracks: [] };

function subtitlesQuery(gateway: SubtitleGateway, sessionId: string, ordinal: number) {
  return {
    queryKey: ["library", "audio-subtitles", sessionId, ordinal],
    queryFn: () => gateway.readAudioSubtitles?.(sessionId, ordinal) ?? Promise.resolve(NONE),
    staleTime: Infinity,
    gcTime: 30 * 60_000,
    retry: false,
  };
}

/** The subtitles of the track playing, with the next track's read ahead. */
export function useAudioSubtitles(
  gateway: SubtitleGateway,
  sessionId: string | null,
  ordinal: number | null,
  nextOrdinal: number | null,
): AudioSubtitles {
  const queryClient = useQueryClient();
  const readable = Boolean(gateway.readAudioSubtitles) && sessionId !== null;
  const query = useQuery({
    ...subtitlesQuery(gateway, sessionId ?? "", ordinal ?? -1),
    enabled: readable && ordinal !== null,
  });
  useEffect(() => {
    if (!readable || sessionId === null || nextOrdinal === null) return;
    void queryClient.prefetchQuery(subtitlesQuery(gateway, sessionId, nextOrdinal));
  }, [gateway, nextOrdinal, queryClient, readable, sessionId]);
  return (readable && query.data) || NONE;
}

type SubtitlePackGateway = Pick<LibraryGateway, "readAudioSubtitlePack" | "fetchAudioSubtitlePack">;

/**
 * Where the work's subtitle pack stands for the listener (ADR 0111):
 * offered with Get, being got, or a reason it could not be got. A newer
 * pack replacing the one kept is fetched without a word, and if that fails
 * the one kept stays.
 */
export type SubtitlePackOffer = "offer" | "getting" | Exclude<AudioSubtitlePackFetch, "fetched">;

/** The work's subtitle pack while a track of it plays, and the way to get it. */
export function useAudioSubtitlePack(
  gateway: SubtitlePackGateway,
  sessionId: string | null,
  ordinal: number | null,
): { offer: SubtitlePackOffer | null; get: (corrections: CorrectionsAnswer | null) => void } {
  const queryClient = useQueryClient();
  const ordinalRef = useRef(ordinal);
  if (ordinal !== null) ordinalRef.current = ordinal;
  const readable = Boolean(gateway.readAudioSubtitlePack && gateway.fetchAudioSubtitlePack) && sessionId !== null;
  const packKey = ["library", "audio-subtitle-pack", sessionId ?? ""];
  const pack = useQuery({
    queryKey: packKey,
    queryFn: () =>
      gateway.readAudioSubtitlePack?.(sessionId ?? "", ordinalRef.current ?? 0)
        ?? Promise.resolve<AudioSubtitlePack>("none"),
    enabled: readable && ordinal !== null,
    staleTime: Infinity,
    gcTime: 30 * 60_000,
    retry: false,
  });
  const fetch = useMutation({
    mutationFn: ({ session, corrections = null }: {
      session: string;
      quiet: boolean;
      corrections?: CorrectionsAnswer | null;
    }) =>
      gateway.fetchAudioSubtitlePack?.(session, ordinalRef.current ?? 0, corrections)
        ?? Promise.resolve<AudioSubtitlePackFetch>("unavailable"),
    onSuccess: (outcome, { session }) => {
      if (outcome !== "fetched") return;
      queryClient.setQueryData<AudioSubtitlePack>(["library", "audio-subtitle-pack", session], "ready");
      void queryClient.invalidateQueries({ queryKey: ["library", "audio-subtitles", session] });
    },
  });
  const { mutate, reset } = fetch;
  const state = readable ? pack.data : undefined;
  const fetchedSession = fetch.variables?.session;
  useEffect(() => {
    if (state === "update" && sessionId !== null && fetchedSession !== sessionId) {
      mutate({ session: sessionId, quiet: true });
    }
  }, [fetchedSession, mutate, sessionId, state]);
  useEffect(() => reset, [reset, sessionId]);

  const get = useCallback((corrections: CorrectionsAnswer | null) => {
    if (sessionId !== null) mutate({ session: sessionId, quiet: false, corrections });
  }, [mutate, sessionId]);

  const ours = readable && fetchedSession === sessionId && !fetch.variables?.quiet;
  let offer: SubtitlePackOffer | null = state === "offer" ? "offer" : null;
  if (ours && fetch.isPending) offer = "getting";
  else if (ours && fetch.data && fetch.data !== "fetched") offer = fetch.data;
  else if (ours && fetch.isError) offer = "unavailable";
  return { offer, get };
}

type MadeSubtitlesGateway = Pick<
  LibraryGateway,
  | "readMadeSubtitles"
  | "makeAudioSubtitles"
  | "pauseMadeSubtitles"
  | "resumeMadeSubtitles"
  | "cancelMadeSubtitles"
  | "translateMadeSubtitlesAgain"
  | "subscribeMadeSubtitles"
>;

export const madeSubtitlesKey = (installationId: string) => ["library", "made-subtitles", installationId];

export interface MadeSubtitles {
  /** Null where the app cannot make subtitles. */
  view: MadeSubtitlesView | null;
  /** A request failed before the job could tell why. */
  failed: boolean;
  make: (again: boolean, corrections?: CorrectionsAnswer | null) => void;
  pause: () => void;
  resume: () => void;
  cancel: () => void;
  translateAgain: () => void;
}

/** One at a time: a word list is kept before anything asked for after it starts. */
const madeSubtitlesScope = (installationId: string) => ({ id: `made-subtitles:${installationId}` });

/**
 * The work's subtitles made with the player's AI (ADR 0112). The job runs in
 * the launcher, so leaving the page does not stop it; each change it
 * announces reads the track's subtitles again, so a track's lines show as
 * soon as they are made.
 */
export function useMadeSubtitles(
  gateway: MadeSubtitlesGateway,
  installationId: string | null,
  sessionId: string | null,
  ordinal: number | null,
): MadeSubtitles {
  const queryClient = useQueryClient();
  const readable = Boolean(gateway.readMadeSubtitles && gateway.makeAudioSubtitles) && installationId !== null;
  const work = installationId ?? "";
  const key = madeSubtitlesKey(work);
  const query = useQuery({
    queryKey: key,
    queryFn: () => gateway.readMadeSubtitles?.(work) ?? Promise.reject(new Error("unavailable")),
    enabled: readable,
    retry: false,
  });

  const sessionRef = useRef(sessionId);
  sessionRef.current = sessionId;
  const ordinalRef = useRef(ordinal);
  if (ordinal !== null) ordinalRef.current = ordinal;

  useEffect(() => {
    if (!readable || !gateway.subscribeMadeSubtitles) return;
    return gateway.subscribeMadeSubtitles((view) => {
      if (view.installationId !== work) return;
      // A read still in flight began before this change: its answer is older.
      const key = madeSubtitlesKey(work);
      void queryClient.cancelQueries({ queryKey: key }).then(() => queryClient.setQueryData(key, view));
      const session = sessionRef.current;
      if (session !== null) void queryClient.invalidateQueries({ queryKey: ["library", "audio-subtitles", session] });
    });
  }, [gateway, queryClient, readable, work]);

  const action = useMutation({
    scope: madeSubtitlesScope(work),
    mutationFn: (
      request: { kind: "make"; again: boolean; corrections: CorrectionsAnswer | null } | { kind: "pause" | "resume" | "cancel" | "translateAgain" },
    ): Promise<MadeSubtitlesView> => {
      if (request.kind === "make") {
        const session = sessionRef.current;
        if (session === null || !gateway.makeAudioSubtitles) return Promise.reject(new Error("no session"));
        return gateway.makeAudioSubtitles(session, ordinalRef.current ?? 0, request.again, request.corrections);
      }
      const call = {
        pause: gateway.pauseMadeSubtitles,
        resume: gateway.resumeMadeSubtitles,
        cancel: gateway.cancelMadeSubtitles,
        translateAgain: gateway.translateMadeSubtitlesAgain,
      }[request.kind];
      return call && readable ? call.call(gateway, work) : Promise.reject(new Error("unavailable"));
    },
    // Read again rather than kept: the job may have announced a later state
    // before this answer arrived.
    onSuccess: (_view, request) => {
      void queryClient.invalidateQueries({ queryKey: madeSubtitlesKey(work) });
      const session = sessionRef.current;
      if ((request.kind === "cancel" || (request.kind === "make" && request.corrections)) && session !== null) {
        void queryClient.invalidateQueries({ queryKey: ["library", "audio-subtitles", session] });
      }
    },
  });
  const { mutate } = action;
  const make = useCallback(
    (again: boolean, corrections: CorrectionsAnswer | null = null) => mutate({ kind: "make", again, corrections }),
    [mutate],
  );
  const pause = useCallback(() => mutate({ kind: "pause" }), [mutate]);
  const resume = useCallback(() => mutate({ kind: "resume" }), [mutate]);
  const cancel = useCallback(() => mutate({ kind: "cancel" }), [mutate]);
  const translateAgain = useCallback(() => mutate({ kind: "translateAgain" }), [mutate]);
  const view = readable ? query.data ?? null : null;
  const failed = readable && action.isError;
  return useMemo(
    () => ({ view, failed, make, pause, resume, cancel, translateAgain }),
    [cancel, failed, make, pause, resume, translateAgain, view],
  );
}

/** The work's word list (ADR 0119) as the Text tab shows it. */
export interface SubtitleWords {
  entries: SubtitleWord[];
  /** The last change could not be kept. */
  failed: boolean;
}

type SubtitleWordsGateway = Pick<LibraryGateway, "readSubtitleWords" | "saveSubtitleWords">;

/** The work's word list, shown changed at once; null where the app keeps none. */
export function useSubtitleWords(
  gateway: SubtitleWordsGateway,
  installationId: string | null,
): { words: SubtitleWords | null; saveWords: (words: SubtitleWord[]) => void } {
  const queryClient = useQueryClient();
  const work = installationId ?? "";
  const key = ["library", "subtitle-words", work];
  const mutationKey = ["library", "save-subtitle-words", work];
  const readable = Boolean(gateway.readSubtitleWords && gateway.saveSubtitleWords) && installationId !== null;
  const { data } = useQuery({
    queryKey: key,
    queryFn: () => gateway.readSubtitleWords?.(work) ?? Promise.resolve([]),
    enabled: readable,
    staleTime: Infinity,
    retry: false,
  });
  const { mutate: saveWords, isError } = useMutation({
    mutationKey,
    scope: madeSubtitlesScope(work),
    mutationFn: (words: SubtitleWord[]) =>
      gateway.saveSubtitleWords?.(work, words) ?? Promise.reject(new Error("unavailable")),
    onMutate: (words) => {
      void queryClient.cancelQueries({ queryKey: key });
      queryClient.setQueryData(key, words);
    },
    onSuccess: (kept) => {
      if (queryClient.isMutating({ mutationKey }) === 1) queryClient.setQueryData(key, kept);
    },
    onError: () => queryClient.invalidateQueries({ queryKey: key }),
  });
  const words = useMemo(
    () => (readable && data ? { entries: data, failed: isError } : null),
    [data, isError, readable],
  );
  return { words, saveWords };
}

/** A correction asked for on one line of a track; `id` tells its answer apart. */
export interface LineCorrection {
  id: string;
  sessionId: string;
  ordinal: number;
  changes: SubtitleLineChange[];
}

/** The player's corrections (ADR 0118) as the Text tab shows them. */
export interface LineCorrections {
  /** The track the lines are of. */
  track: { sessionId: string; ordinal: number };
  /** Lines corrected in the whole work. */
  count: number;
  /** How the last correction asked for ended. */
  answer: { id: string; saved: boolean } | null;
  /** Lines whose corrections could not be kept over new subtitles, until the note is closed. */
  lost: number;
}

type CorrectionsGateway = Pick<LibraryGateway, "correctAudioSubtitles" | "settleSubtitleCorrections">;

/**
 * The player's corrections of the work whose track plays. Those kept over
 * new subtitles are settled on them as soon as every new line is in.
 */
export function useSubtitleCorrections(
  gateway: CorrectionsGateway,
  sessionId: string | null,
  ordinal: number | null,
  subtitles: AudioSubtitles,
): { corrections: LineCorrections | null; correct: (request: LineCorrection) => void; closeNote: () => void } {
  const queryClient = useQueryClient();
  const [note, setNote] = useState({ sessionId, lost: 0 });
  const { mutate: correct, data: saved, variables: asked, isError } = useMutation({
    mutationFn: (request: LineCorrection) =>
      gateway.correctAudioSubtitles?.(request.sessionId, request.ordinal, request.changes)
        ?? Promise.reject(new Error("unavailable")),
    onSuccess: async (changed, request) => {
      const session = ["library", "audio-subtitles", request.sessionId];
      // A read still in flight began before this change: its answer is older.
      await queryClient.cancelQueries({ queryKey: session });
      await queryClient.invalidateQueries({ queryKey: session, refetchType: "none" });
      queryClient.setQueryData([...session, request.ordinal], changed);
    },
  });
  const { mutate: settle } = useMutation({
    mutationFn: ({ session, track }: { session: string; track: number }) =>
      gateway.settleSubtitleCorrections?.(session, track) ?? Promise.resolve(0),
    onSuccess: (lost, { session }) => {
      if (lost > 0) setNote({ sessionId: session, lost });
      void queryClient.invalidateQueries({ queryKey: ["library", "audio-subtitles", session] });
    },
  });
  useEffect(() => {
    if (subtitles.correctionsUnsettled && sessionId !== null && ordinal !== null) {
      settle({ session: sessionId, track: ordinal });
    }
  }, [ordinal, sessionId, settle, subtitles]);
  const closeNote = useCallback(() => setNote({ sessionId: null, lost: 0 }), []);

  const askedId = asked?.id ?? null;
  const ended = saved !== undefined || isError;
  const answer = useMemo(
    () => (askedId !== null && ended ? { id: askedId, saved: !isError } : null),
    [askedId, ended, isError],
  );
  const possible = Boolean(gateway.correctAudioSubtitles);
  const count = subtitles.correctedLines ?? 0;
  const lost = note.sessionId === sessionId ? note.lost : 0;
  const corrections = useMemo<LineCorrections | null>(
    () => possible && sessionId !== null && ordinal !== null
      ? { track: { sessionId, ordinal }, count, answer, lost }
      : null,
    [answer, count, lost, ordinal, possible, sessionId],
  );
  return { corrections, correct, closeNote };
}

/** Whether a track of this session has shown it has subtitles: the Text tab stays from then on. */
export function useSessionHasSubtitles(sessionId: string | null, found: boolean): boolean {
  const [session, setSession] = useState<string | null>(null);
  useEffect(() => {
    if (found && sessionId !== null) setSession(sessionId);
  }, [found, sessionId]);
  return found || (sessionId !== null && session === sessionId);
}

export function useAudioSubtitleSetting() {
  const [setting, setSetting] = useState<AudioSubtitleSetting>(() => readAudioSubtitleSetting());
  const change = useCallback((next: (current: AudioSubtitleSetting) => AudioSubtitleSetting) => {
    setSetting((current) => {
      const changed = next(current);
      writeAudioSubtitleSetting(changed);
      return changed;
    });
  }, []);
  const choose = useCallback((choice: SubtitleChoice) => change((current) => chooseSubtitles(current, choice)), [change]);
  const chooseScript = useCallback(
    (script: JapaneseScript) => change((current) => ({ ...current, script })),
    [change],
  );
  return { setting, choose, chooseScript };
}

/**
 * The index of the cue showing in each list, followed from the playing
 * element every frame while it plays and the page is visible, so a line
 * starts with its voice; WebKitGTK reports time and text tracks only four
 * times a second. React hears only of a change of line.
 */
export function useShowingCues(
  lists: readonly (readonly CueTime[])[],
  readPosition: () => number,
  playing: boolean,
  positionSeconds: number,
): number[] {
  const listsRef = useRef(lists);
  listsRef.current = lists;
  const readRef = useRef(readPosition);
  readRef.current = readPosition;
  const [showing, setShowing] = useState<number[]>(() => lists.map(() => -1));
  const showingRef = useRef(showing);

  const update = useCallback(() => {
    const milliseconds = readRef.current() * 1_000;
    const next = listsRef.current.map((cues) => activeCueIndex(cues, milliseconds));
    const current = showingRef.current;
    if (current.length === next.length && current.every((index, at) => index === next[at])) return;
    showingRef.current = next;
    setShowing(next);
  }, []);

  const visible = usePageVisible();
  useEffect(() => {
    update();
  }, [lists, positionSeconds, update]);

  useEffect(() => {
    if (!playing || !visible || lists.every((cues) => cues.length === 0)) return;
    let frame = requestAnimationFrame(function tick() {
      update();
      frame = requestAnimationFrame(tick);
    });
    return () => cancelAnimationFrame(frame);
  }, [lists, playing, update, visible]);

  return showing;
}

function usePageVisible(): boolean {
  const [visible, setVisible] = useState(() => typeof document === "undefined" || document.visibilityState !== "hidden");
  useEffect(() => {
    const changed = () => setVisible(document.visibilityState !== "hidden");
    document.addEventListener("visibilitychange", changed);
    return () => document.removeEventListener("visibilitychange", changed);
  }, []);
  return visible;
}
