import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from "react";
import { useQueryClient } from "@tanstack/react-query";

import { errorMessage } from "../../app/errorMessage";
import {
  clampPlaybackPosition,
  clampPlaybackRate,
  restorePlaybackPosition,
  resumePlaybackPosition,
} from "./audioPlayer";
import { useMaterializedMediaSource, type MediaAssetFailure } from "./mediaAsset";
import { useBoundKeys } from "../../preferences/KeyBindingsProvider";
import { orderedSessionItems, stepTarget } from "./mediaSession";
import { createMediaSessionWriter, type MediaPlace, type MediaSessionWriter } from "./mediaSessionWriter";
import {
  clampSoundVolume,
  clampVoiceSetting,
  readSoundRoom,
  writeSoundRoom,
  type BackgroundSound,
  type BackgroundSoundSetting,
  type SleepTimerChoice,
  type SoundRoomSettings,
} from "./soundRoom";
import { changeEqualizer, type EqualizerChange } from "./equalizer";
import { soundRoomAvailable, useSleepTimer, useSoundRoomEngine } from "./useSoundRoom";
import type { SubtitleStyle, VideoFit } from "./videoPlayerModel";
import type {
  AudioSource,
  LibraryGateway,
  MediaRepeatMode,
  MediaSession,
  MediaSessionItem,
  NativeVideoSubtitle,
} from "./types";

export type MediaPlaybackGateway = Pick<
  LibraryGateway,
  | "openMediaSession"
  | "openAudioSource"
  | "openPersonalizedVoiceQueue"
  | "closeMediaSession"
  | "updateMediaProgress"
  | "updateMediaQueueSettings"
  | "mediaAssetUrl"
  | "audioDelivery"
>;

export interface VideoPlaybackRegistration {
  session: MediaSession;
  item: MediaSessionItem;
  items: MediaSessionItem[];
  playing: boolean;
  positionSeconds: number;
  durationSeconds: number | null;
  volume: number;
  loading: boolean;
  error: string;
  failure: MediaAssetFailure | null;
  fit: VideoFit;
  ambient: boolean;
  fullscreen: boolean;
  subtitles: NativeVideoSubtitle[];
  subtitleTrack: number | null;
  subtitleError: boolean;
  subtitleStyle: SubtitleStyle;
  /** Whether the player shows its controls now; in fullscreen the dock follows. */
  controlsVisible: boolean;
  toggle: () => void;
  seek: (positionSeconds: number, persistProgress?: boolean) => void;
  skip: (offsetSeconds: number) => void;
  selectOrdinal: (ordinal: number, positionSeconds?: number) => void;
  step: (direction: -1 | 1) => void;
  setVolume: (volume: number) => void;
  toggleMute: () => void;
  setRepeatMode: (mode: MediaRepeatMode) => void;
  setShuffle: (shuffle: boolean) => void;
  setFit: (fit: VideoFit) => void;
  setAmbient: (enabled: boolean) => void;
  toggleFullscreen: () => void;
  setSubtitle: (track: number | null) => void;
  setSubtitleStyle: (style: SubtitleStyle) => void;
  setPlaybackRate: (rate: number) => void;
  /** Only a video playing in the page has its sound within reach of the equalizer (ADR 0126). */
  canEqualize: boolean;
  /** Only a video playing in the page can go into a picture-in-picture window. */
  canPictureInPicture: boolean;
  togglePictureInPicture: () => void;
  bufferedSeconds: number;
  close: () => void;
}

/** A player page's full screen, over which the bottom bar lies and with whose controls it leaves. */
export interface PlayerDisplayControls {
  fullscreen: boolean;
  controlsVisible: boolean;
  toggleFullscreen: () => void;
}

export interface VideoDisplayControls extends PlayerDisplayControls {
  fit: VideoFit;
  ambient: boolean;
  subtitles: NativeVideoSubtitle[];
  subtitleTrack: number | null;
  subtitleError: boolean;
  subtitleStyle: SubtitleStyle;
  setFit: (fit: VideoFit) => void;
  setAmbient: (enabled: boolean) => void;
  setSubtitle: (track: number | null) => void;
  setSubtitleStyle: (style: SubtitleStyle) => void;
  canEqualize: boolean;
  canPictureInPicture: boolean;
  togglePictureInPicture: () => void;
}

/** The audio page's full screen (ADR 0115), while that page shows the work playing. */
export interface AudioDisplayControls extends PlayerDisplayControls {
  leaveFullscreen: () => Promise<void>;
  /** The drawer, which full screen keeps away until asked for; null while it is in a window of its own. */
  panel: { id: string; shown: boolean; toggle: () => void } | null;
}

/** The audio player's sound room (ADR 0108); audio only. */
export interface SoundRoomControls {
  /** Whether this engine has Web Audio; without it only the sleep timer works. */
  available: boolean;
  settings: SoundRoomSettings;
  setSound: (sound: BackgroundSound, change: Partial<BackgroundSoundSetting>) => void;
  setBalance: (balance: number) => void;
  setTone: (tone: number) => void;
  /** The equalizer (ADR 0126), which acts on the voice as Balance and Tone do. */
  changeEqualizer: (change: EqualizerChange) => void;
  sleepTimer: SleepTimerChoice;
  /** Whole seconds left of a minutes timer; null for "End of track" and off. */
  sleepRemainingSeconds: number | null;
  setSleepTimer: (choice: SleepTimerChoice) => void;
}

export interface MediaPlaybackValue {
  session: MediaSession | null;
  /** The same while the listener stays with one work, whichever of its audio plays (ADR 0116). */
  playerId: string | null;
  item: MediaSessionItem | null;
  items: MediaSessionItem[];
  playing: boolean;
  positionSeconds: number;
  /**
   * The position this moment, read from the playing element itself;
   * `positionSeconds` follows it only as often as the runtime reports time.
   */
  readPosition: () => number;
  durationSeconds: number | null;
  volume: number;
  loading: boolean;
  error: string;
  failure: MediaAssetFailure | null;
  analyser: AnalyserNode | null;
  /** Asks for the analyser while a live visual shows; call the returned function when it no longer does. */
  enableAnalyser: () => () => void;
  soundRoom: SoundRoomControls;
  videoDisplay: VideoDisplayControls | null;
  audioDisplay: AudioDisplayControls | null;
  /** Called by the audio page with its full screen, and with null when it goes. */
  publishAudioDisplay: (display: AudioDisplayControls | null) => void;
  playbackRate: number;
  setPlaybackRate: (rate: number) => void;
  bufferedSeconds: number;
  openWork: (installationId: string) => Promise<MediaSession | null>;
  openVoiceQueue: () => Promise<MediaSession | null>;
  /**
   * Plays another choice of the audio of the work that plays, or only opens
   * it without `play`; false when it could not.
   */
  openAudioSource: (source: AudioSource, startAt?: string | null, play?: boolean) => Promise<boolean>;
  /**
   * Goes on with other tracks: the player's list changed while it plays.
   * `leaving` is no longer in it and goes once another track plays.
   */
  changeTracks: (session: MediaSession, leaving: number | null) => void;
  toggle: () => void;
  seek: (positionSeconds: number, persistProgress?: boolean) => void;
  skip: (offsetSeconds: number) => void;
  selectOrdinal: (ordinal: number, positionSeconds?: number) => void;
  step: (direction: -1 | 1) => void;
  setVolume: (volume: number) => void;
  /** Silences, or brings back the volume from before the silence. */
  toggleMute: () => void;
  setRepeatMode: (mode: MediaRepeatMode) => void;
  setShuffle: (shuffle: boolean) => void;
  close: () => void;
  publishVideoPlayback: (playback: VideoPlaybackRegistration) => void;
  releaseVideoPlayback: (sessionId: string) => void;
}

const MediaPlaybackContext = createContext<MediaPlaybackValue | null>(null);

export interface PlaybackStore {
  read: () => MediaPlaybackValue;
  subscribe: (listener: () => void) => () => void;
}

/** The same player as `MediaPlaybackContext`, whose own value never changes. */
const PlaybackStoreContext = createContext<PlaybackStore | null>(null);

interface PendingPlaybackRestore {
  sessionId: string;
  itemOrdinal: number;
  positionSeconds: number;
  completed: boolean;
}

export function MediaPlaybackProvider({
  gateway,
  children,
}: {
  gateway: MediaPlaybackGateway;
  children: ReactNode;
}) {
  const queryClient = useQueryClient();
  const audioRef = useRef<HTMLAudioElement>(null);
  const reportedSecondRef = useRef(-1);
  const shouldPlayRef = useRef(false);
  const playAttemptRef = useRef(0);
  const resumePlaybackRef = useRef(false);
  const pendingRestoreRef = useRef<PendingPlaybackRestore | null>(null);
  const preparedSourceRef = useRef("");
  const writerRef = useRef<{ session: MediaSession["id"]; writer: MediaSessionWriter } | null>(null);
  const leavingWorkRef = useRef<Promise<void> | null>(null);
  const changingSourceRef = useRef(false);
  const leavingRef = useRef<number | null>(null);
  const progressRequestRef = useRef(0);
  const sessionRef = useRef<MediaSession | null>(null);
  const videoPlaybackRef = useRef<VideoPlaybackRegistration | null>(null);
  const [session, setSession] = useState<MediaSession | null>(null);
  const [playerId, setPlayerId] = useState<string | null>(null);
  const [videoPlayback, setVideoPlayback] = useState<VideoPlaybackRegistration | null>(null);
  const [audioDisplay, publishAudioDisplay] = useState<AudioDisplayControls | null>(null);
  const [ordinal, setOrdinal] = useState<number | null>(null);
  const ordinalRef = useRef(ordinal);
  ordinalRef.current = ordinal;
  const [prepareRequest, setPrepareRequest] = useState(0);
  const [playing, setPlaying] = useState(false);
  const [positionSeconds, setPositionSeconds] = useState(0);
  const positionRef = useRef(positionSeconds);
  positionRef.current = positionSeconds;
  const [durationSeconds, setDurationSeconds] = useState<number | null>(null);
  const [volume, setStoredVolume] = useState(1);
  const [playbackRate, setStoredPlaybackRate] = useState(1);
  const [error, setError] = useState("");
  const [decodeFailure, setDecodeFailure] = useState<MediaAssetFailure | null>(null);
  const [intendsToPlay, setIntendsToPlay] = useState(false);
  // A new element whenever the sound room lets go of the old one: an element
  // once routed through Web Audio stays routed there for its whole life.
  const [elementKey, setElementKey] = useState(0);
  const [analyserNeeds, setAnalyserNeeds] = useState(0);
  const [soundRoomSettings, setSoundRoomSettings] = useState<SoundRoomSettings>(() => readSoundRoom());
  const soundRoomRef = useRef(soundRoomSettings);
  const [soundRoomUsable] = useState(soundRoomAvailable);
  const volumeRef = useRef(volume);
  const sleepFadeRef = useRef(1);
  const levelRef = useRef(1);
  const pauseForSleepRef = useRef<() => void>(() => undefined);

  const wantPlayback = useCallback((wanted: boolean) => {
    shouldPlayRef.current = wanted;
    setIntendsToPlay(wanted);
  }, []);

  const engine = useSoundRoomEngine({
    audioRef,
    settings: soundRoomSettings,
    analyserWanted: analyserNeeds > 0 && !videoPlayback,
    sessionOpen: session !== null && !videoPlayback,
    bedOpen: intendsToPlay && session !== null && !videoPlayback && error === "",
    intendsToPlay,
    playing,
    levelRef,
  });
  const { prepareToPlay, release: releaseSoundRoom, setMaster } = engine;

  // The voice's level is the element's own volume; the background's is the
  // graph's. Both are the listener's volume times the sleep timer's fade.
  const applyOutputLevel = useCallback(() => {
    const level = volumeRef.current * sleepFadeRef.current;
    levelRef.current = level;
    if (audioRef.current) audioRef.current.volume = level;
    setMaster(level);
  }, [setMaster]);

  const sleepTimer = useSleepTimer({
    playing,
    audioRef,
    onFade: (fade) => {
      if (fade === sleepFadeRef.current) return;
      sleepFadeRef.current = fade;
      applyOutputLevel();
    },
    onElapsed: () => pauseForSleepRef.current(),
  });
  const sleepChoiceRef = sleepTimer.choiceRef;
  const expireSleepTimer = sleepTimer.expire;

  const replaceReleasedElement = useCallback((always: boolean) => {
    if (!releaseSoundRoom(always)) return;
    const released = audioRef.current;
    if (released) {
      released.pause();
      released.removeAttribute("src");
      released.load();
    }
    setElementKey((key) => key + 1);
  }, [releaseSoundRoom]);

  // By what the order comes from: each saved position brings a new session.
  const items = useMemo(
    () => (session ? orderedSessionItems(session) : []),
    [session?.id, session?.items, session?.shuffle],
  );
  const item = items.find((candidate) => candidate.ordinal === ordinal) ?? null;
  const source = session && item ? gateway.mediaAssetUrl(session.id, item.ordinal) : "";
  const playable = useMaterializedMediaSource(source, gateway.audioDelivery);

  const playCurrent = useCallback(async () => {
    const element = audioRef.current;
    wantPlayback(true);
    if (
      !element
      || !playable.url
      || preparedSourceRef.current !== playable.url
      || element.readyState < HTMLMediaElement.HAVE_CURRENT_DATA
      || element.seeking
    ) {
      return false;
    }
    const attempt = playAttemptRef.current + 1;
    playAttemptRef.current = attempt;
    const resumePlayback = resumePlaybackRef.current;
    resumePlaybackRef.current = false;
    setError("");
    if (sleepChoiceRef.current === "off" && sleepFadeRef.current < 1) {
      sleepFadeRef.current = 1;
      applyOutputLevel();
    }
    try {
      const waiting = prepareToPlay();
      if (waiting) {
        await waiting;
        if (playAttemptRef.current !== attempt || !shouldPlayRef.current) return false;
      }
      if (resumePlayback) {
        element.currentTime = resumePlaybackPosition(
          element.currentTime,
          Number.isFinite(element.duration) && element.duration > 0 ? element.duration : null,
          element.ended,
        );
      }
      await element.play();
      if (!shouldPlayRef.current) {
        element.pause();
        return false;
      }
      if (playAttemptRef.current !== attempt) return false;
      setPlaying(true);
      return true;
    } catch (cause) {
      // A pause, a track change or a replaced element ends a pending play;
      // only the attempt still current reports its failure.
      if (playAttemptRef.current !== attempt) return false;
      setPlaying(false);
      setError(errorMessage(cause));
      return false;
    }
  }, [applyOutputLevel, playable.url, prepareToPlay, sleepChoiceRef, wantPlayback]);

  const invalidateActivity = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: ["library", "shelves"] });
  }, [queryClient]);

  const persist = useCallback((
    current: MediaSession,
    itemOrdinal: number,
    position: number,
    duration: number | null,
    status: "active" | "paused" | "completed",
  ) => {
    const writer = writerRef.current;
    if (writer?.session !== current.id) return;
    const place = {
      itemOrdinal,
      positionMs: Math.round(position * 1_000),
      durationMs: duration === null ? null : Math.round(duration * 1_000),
      completed: status === "completed",
      status,
    } as const;
    const requestNumber = progressRequestRef.current + 1;
    progressRequestRef.current = requestNumber;
    void writer.writer.save(place).then((updated) => {
      if (!updated || requestNumber !== progressRequestRef.current) return;
      setSession((active) => {
        if (active?.id !== updated.id) return active;
        // The tracks may have changed since this was asked.
        const next = { ...updated, items: active.items };
        sessionRef.current = next;
        return next;
      });
    }).catch(() => undefined);
  }, []);

  const adopt = useCallback((next: MediaSession, takesOver = false, play = true) => {
    playAttemptRef.current += 1;
    wantPlayback(play);
    leavingRef.current = null;
    resumePlaybackRef.current = false;
    preparedSourceRef.current = "";
    pendingRestoreRef.current = {
      sessionId: next.id,
      itemOrdinal: next.progress.itemOrdinal,
      positionSeconds: next.progress.positionMs / 1_000,
      completed: next.progress.completed,
    };
    audioRef.current?.pause();
    replaceReleasedElement(false);
    writerRef.current = { session: next.id, writer: createMediaSessionWriter(gateway, next) };
    sessionRef.current = next;
    setSession(next);
    if (!takesOver) setPlayerId(next.id);
    setOrdinal(next.progress.itemOrdinal);
    setPositionSeconds(next.progress.positionMs / 1_000);
    setDurationSeconds(next.progress.durationMs === null ? null : next.progress.durationMs / 1_000);
    setPlaying(false);
    setError("");
    setDecodeFailure(null);
    reportedSecondRef.current = -1;
    setPrepareRequest((current) => current + 1);
    return next;
  }, [gateway, replaceReleasedElement, wantPlayback]);

  const readPosition = useCallback(() => {
    const element = audioRef.current;
    return element && preparedSourceRef.current && Number.isFinite(element.currentTime)
      ? element.currentTime
      : positionRef.current;
  }, []);

  // While it plays the place is saved once a second, so leaving has the rest
  // of that second to save. A pause has saved its own.
  const unsavedPlace = useCallback((): MediaPlace | null => {
    const element = audioRef.current;
    const { current: itemOrdinal } = ordinalRef;
    if (!element || itemOrdinal === null || !shouldPlayRef.current || !preparedSourceRef.current) return null;
    const duration = Number.isFinite(element.duration) && element.duration > 0 ? element.duration : null;
    const position = readPosition();
    // A place this near the end would start the track over; the one saved
    // before it goes on into the next track.
    if (restorePlaybackPosition(position, duration) < position) return null;
    return {
      itemOrdinal,
      positionMs: Math.round(position * 1_000),
      durationMs: duration === null ? null : Math.round(duration * 1_000),
      completed: false,
      status: "paused",
    };
  }, [readPosition]);

  const saveLastPlace = useCallback(() => {
    const place = unsavedPlace();
    if (place && writerRef.current) leavingWorkRef.current = writerRef.current.writer.leave(place);
  }, [unsavedPlace]);

  const stopPublishedVideo = useCallback(() => {
    const active = videoPlaybackRef.current;
    if (!active) return;
    videoPlaybackRef.current = null;
    setVideoPlayback(null);
    active.close();
  }, []);

  const openInstead = useCallback(async (open: () => Promise<MediaSession>) => {
    // What opens may start from the place left here.
    saveLastPlace();
    await leavingWorkRef.current;
    const next = await open();
    // The audio went on while that opened.
    saveLastPlace();
    return adopt(next);
  }, [adopt, saveLastPlace]);

  const openWork = useCallback(async (installationId: string) => {
    try {
      stopPublishedVideo();
      const element = audioRef.current;
      if (session?.installationId === installationId && element && playable.url) {
        resumePlaybackRef.current = element.paused;
        await playCurrent();
        return session;
      }
      return await openInstead(() => gateway.openMediaSession(installationId));
    } catch (cause) {
      setError(errorMessage(cause));
      return null;
    }
  }, [gateway, openInstead, playable.url, playCurrent, session, stopPublishedVideo]);

  const openVoiceQueue = useCallback(async () => {
    try {
      stopPublishedVideo();
      return await openInstead(() => gateway.openPersonalizedVoiceQueue());
    } catch (cause) {
      setError(errorMessage(cause));
      return null;
    }
  }, [gateway, openInstead, stopPublishedVideo]);

  const selectOrdinal = useCallback((next: number, positionSeconds = 0) => {
    const current = sessionRef.current;
    if (!current) return;
    const position = Math.max(0, Number.isFinite(positionSeconds) ? positionSeconds : 0);
    const leaving = leavingRef.current;
    if (leaving !== null && leaving !== next) {
      leavingRef.current = null;
      const left = { ...current, items: current.items.filter((entry) => entry.ordinal !== leaving) };
      sessionRef.current = left;
      setSession(left);
    }
    playAttemptRef.current += 1;
    wantPlayback(true);
    resumePlaybackRef.current = false;
    preparedSourceRef.current = "";
    pendingRestoreRef.current = {
      sessionId: current.id,
      itemOrdinal: next,
      positionSeconds: position,
      completed: false,
    };
    audioRef.current?.pause();
    replaceReleasedElement(false);
    setOrdinal(next);
    setPositionSeconds(position);
    setDurationSeconds(null);
    setPlaying(false);
    setError("");
    setDecodeFailure(null);
    reportedSecondRef.current = -1;
    setPrepareRequest((current) => current + 1);
  }, [replaceReleasedElement, wantPlayback]);

  const openAudioSource = useCallback(async (source: AudioSource, startAt: string | null = null, play = true) => {
    const current = sessionRef.current;
    const writer = writerRef.current;
    const open = gateway.openAudioSource?.bind(gateway);
    if (!open || changingSourceRef.current) return false;
    if (!current || current.kind !== "work" || ordinal === null || writer?.session !== current.id) return false;
    const { installationId } = current;
    const place = {
      itemOrdinal: ordinal,
      positionMs: Math.round(readPosition() * 1_000),
      durationMs: durationSeconds === null ? null : Math.round(durationSeconds * 1_000),
      completed: false,
      status: playing ? "active" : "paused",
    } as const;
    changingSourceRef.current = true;
    try {
      const next = await writer.writer.handOver(place, () => open(installationId, source));
      // Closed, or replaced by another work, meanwhile.
      if (sessionRef.current?.id !== current.id) return false;
      const list = next ?? current;
      const start = startAt === null ? undefined : list.items.find((entry) => entry.relativePath === startAt);
      if (next) {
        adopt(start ? {
          ...next,
          progress: { ...next.progress, itemOrdinal: start.ordinal, positionMs: 0, durationMs: null, completed: false },
        } : next, true, play);
      } else if (start) selectOrdinal(start.ordinal);
      else if (play && audioRef.current?.paused) await playCurrent();
      void queryClient.invalidateQueries({ queryKey: ["library", "media", "items", installationId] });
      invalidateActivity();
      return true;
    } catch (cause) {
      if (sessionRef.current?.id === current.id) setError(errorMessage(cause));
      return false;
    } finally {
      changingSourceRef.current = false;
    }
  }, [adopt, durationSeconds, gateway, invalidateActivity, ordinal, playCurrent, playing, queryClient, readPosition, selectOrdinal]);

  const changeTracks = useCallback((next: MediaSession, leaving: number | null) => {
    const current = sessionRef.current;
    if (!current || current.kind !== "work" || current.installationId !== next.installationId) return;
    if (current.id === next.id) {
      const changed = { ...current, items: next.items };
      writerRef.current?.writer.changeItems(next.items);
      leavingRef.current = leaving;
      sessionRef.current = changed;
      setSession(changed);
      return;
    }
    // The session that took over after the last track's end: its files are
    // served under its own name only.
    const path = current.items.find((entry) => entry.ordinal === ordinal)?.relativePath;
    const at = next.items.find((entry) => entry.relativePath === path);
    adopt(at ? {
      ...next,
      progress: {
        ...next.progress,
        itemOrdinal: at.ordinal,
        positionMs: Math.round(readPosition() * 1_000),
        completed: false,
      },
    } : next, true, shouldPlayRef.current);
    leavingRef.current = leaving;
  }, [adopt, ordinal, readPosition]);

  const closeAudio = useCallback(() => {
    const current = sessionRef.current;
    const place = unsavedPlace() ?? undefined;
    playAttemptRef.current += 1;
    wantPlayback(false);
    resumePlaybackRef.current = false;
    pendingRestoreRef.current = null;
    preparedSourceRef.current = "";
    audioRef.current?.pause();
    replaceReleasedElement(true);
    expireSleepTimer();
    sessionRef.current = null;
    setSession(null);
    setOrdinal(null);
    setPlaying(false);
    setPositionSeconds(0);
    setDurationSeconds(null);
    if (current) {
      leavingWorkRef.current = writerRef.current?.writer.close(place) ?? null;
      writerRef.current = null;
      invalidateActivity();
    }
  }, [expireSleepTimer, invalidateActivity, replaceReleasedElement, unsavedPlace, wantPlayback]);

  const publishVideoPlayback = useCallback((next: VideoPlaybackRegistration) => {
    const changingOwner = videoPlaybackRef.current?.session.id !== next.session.id;
    if (changingOwner && sessionRef.current) closeAudio();
    videoPlaybackRef.current = next;
    setVideoPlayback(next);
  }, [closeAudio]);

  const releaseVideoPlayback = useCallback((sessionId: string) => {
    if (videoPlaybackRef.current?.session.id !== sessionId) return;
    videoPlaybackRef.current = null;
    setVideoPlayback(null);
  }, []);

  const stopAtTheEnd = useCallback(() => {
    wantPlayback(false);
    setPlaying(false);
    invalidateActivity();
  }, [invalidateActivity, wantPlayback]);

  const repeatMode = session?.repeatMode ?? "off";
  const step = useCallback((direction: -1 | 1) => {
    const next = stepTarget(items, ordinal, direction, repeatMode);
    if (next) selectOrdinal(next.ordinal);
    else if (direction === 1 && ordinal !== null && repeatMode !== "all") stopAtTheEnd();
  }, [items, ordinal, repeatMode, selectOrdinal, stopAtTheEnd]);

  const pausePlayback = useCallback(() => {
    const element = audioRef.current;
    playAttemptRef.current += 1;
    wantPlayback(false);
    resumePlaybackRef.current = false;
    setPlaying(false);
    if (!element) return;
    element.pause();
    if (session && ordinal !== null) {
      const duration = Number.isFinite(element.duration) && element.duration > 0
        ? element.duration
        : durationSeconds;
      persist(session, ordinal, element.currentTime, duration, "paused");
    }
  }, [durationSeconds, ordinal, persist, session, wantPlayback]);
  pauseForSleepRef.current = pausePlayback;

  const toggle = useCallback(() => {
    const element = audioRef.current;
    if (!element || !playable.url) return;
    if (element.paused) {
      resumePlaybackRef.current = true;
      void playCurrent();
    } else {
      pausePlayback();
    }
  }, [pausePlayback, playable.url, playCurrent]);

  const seek = useCallback((next: number, persistProgress = true) => {
    const element = audioRef.current;
    const bounded = clampPlaybackPosition(next, durationSeconds);
    setPositionSeconds(bounded);
    if (element && playable.url) element.currentTime = bounded;
    if (persistProgress && session && ordinal !== null) {
      persist(session, ordinal, bounded, durationSeconds, playing ? "active" : "paused");
    }
  }, [durationSeconds, ordinal, persist, playable.url, playing, session]);

  const skip = useCallback((offsetSeconds: number) => {
    const position = audioRef.current?.currentTime ?? positionSeconds;
    seek(position + offsetSeconds);
  }, [positionSeconds, seek]);

  const setVolume = useCallback((next: number) => {
    const bounded = Math.max(0, Math.min(1, next));
    setStoredVolume(bounded);
    volumeRef.current = bounded;
    applyOutputLevel();
  }, [applyOutputLevel]);

  const setPlaybackRate = useCallback((next: number) => {
    const bounded = clampPlaybackRate(next);
    setStoredPlaybackRate(bounded);
    if (audioRef.current) audioRef.current.playbackRate = bounded;
    videoPlaybackRef.current?.setPlaybackRate(bounded);
  }, []);

  const applyQueueSettings = useCallback((repeatMode: MediaRepeatMode, shuffle: boolean) => {
    const writer = writerRef.current;
    if (!session || writer?.session !== session.id) return;
    void writer.writer.saveSettings(repeatMode, shuffle).then(() => {
      setSession((active) => {
        if (active?.id !== session.id) return active;
        const updated = { ...active, repeatMode, shuffle };
        sessionRef.current = updated;
        return updated;
      });
    }).catch(() => undefined);
  }, [session]);

  const setRepeatMode = useCallback((mode: MediaRepeatMode) => {
    if (session) applyQueueSettings(mode, session.shuffle);
  }, [applyQueueSettings, session]);

  const setShuffle = useCallback((shuffle: boolean) => {
    if (session) applyQueueSettings(session.repeatMode, shuffle);
  }, [applyQueueSettings, session]);

  const close = useCallback(() => {
    const active = videoPlaybackRef.current;
    if (active) active.close();
    else closeAudio();
  }, [closeAudio]);

  useEffect(() => {
    const element = audioRef.current;
    if (!element) return;
    preparedSourceRef.current = "";
    setDecodeFailure(null);
    if (!playable.url) {
      if (element.hasAttribute("src")) {
        element.removeAttribute("src");
        element.load();
      }
      return;
    }
    element.src = playable.url;
    element.load();
  }, [elementKey, playable.url]);

  useEffect(() => {
    if (audioRef.current) audioRef.current.volume = levelRef.current;
  }, [elementKey]);

  useEffect(() => {
    const element = audioRef.current;
    if (!element || !playable.url || !session || ordinal === null) return;
    const sessionId = session.id;
    const itemOrdinal = ordinal;
    let disposed = false;
    let awaitingSeek = false;

    const startWhenReady = () => {
      if (disposed || !shouldPlayRef.current) return;
      if (element.readyState >= HTMLMediaElement.HAVE_CURRENT_DATA && !element.seeking) {
        void playCurrent();
        return;
      }
      element.removeEventListener("canplay", startWhenReady);
      element.addEventListener("canplay", startWhenReady, { once: true });
    };

    const finishPreparation = () => {
      if (disposed) return;
      element.removeEventListener("seeked", finishPreparation);
      if (preparedSourceRef.current === playable.url) return;
      awaitingSeek = false;
      preparedSourceRef.current = playable.url;
      startWhenReady();
    };

    const prepare = () => {
      if (disposed) return;
      const duration = Number.isFinite(element.duration) && element.duration > 0
        ? element.duration
        : null;
      const pending = pendingRestoreRef.current;
      const matches = pending?.sessionId === sessionId && pending.itemOrdinal === itemOrdinal;
      const target = restorePlaybackPosition(
        matches ? pending.positionSeconds : 0,
        duration,
        matches ? pending.completed : false,
      );
      pendingRestoreRef.current = null;
      setPositionSeconds(target);
      setDurationSeconds(duration);
      reportedSecondRef.current = Math.floor(target);

      if (Math.abs(element.currentTime - target) <= 0.01) {
        finishPreparation();
        return;
      }
      awaitingSeek = true;
      element.addEventListener("seeked", finishPreparation, { once: true });
      element.currentTime = target;
      if (!element.seeking) finishPreparation();
    };

    preparedSourceRef.current = "";
    if (element.readyState >= HTMLMediaElement.HAVE_METADATA) prepare();
    else element.addEventListener("loadedmetadata", prepare, { once: true });
    return () => {
      disposed = true;
      element.removeEventListener("loadedmetadata", prepare);
      element.removeEventListener("canplay", startWhenReady);
      if (awaitingSeek) element.removeEventListener("seeked", finishPreparation);
    };
  }, [elementKey, ordinal, playCurrent, playable.url, prepareRequest, session?.id]);

  useEffect(() => {
    if (playable.error) setError(playable.error);
  }, [playable.error]);

  const handleTimeUpdate = () => {
    const element = audioRef.current;
    if (!element || !playable.url || preparedSourceRef.current !== playable.url) return;
    const duration = Number.isFinite(element.duration) && element.duration > 0
      ? element.duration
      : durationSeconds;
    const position = clampPlaybackPosition(element.currentTime, duration);
    setPositionSeconds(position);
    setDurationSeconds(duration);
    const whole = Math.floor(position);
    if (whole === reportedSecondRef.current) return;
    reportedSecondRef.current = whole;
    if (session && ordinal !== null) {
      persist(session, ordinal, position, duration, element.paused ? "paused" : "active");
    }
  };

  const handlePlay = () => {
    const element = audioRef.current;
    if (!shouldPlayRef.current) {
      element?.pause();
      return;
    }
    setPlaying(true);
  };

  const handlePause = () => {
    setPlaying(false);
  };

  const handlePlaybackReady = () => {
    const element = audioRef.current;
    setDecodeFailure(null);
    if (
      element
      && element.paused
      && shouldPlayRef.current
      && preparedSourceRef.current === playable.url
    ) {
      void playCurrent();
    }
  };

  const handlePlaybackError = () => {
    const mediaError = audioRef.current?.error;
    setPlaying(false);
    setDecodeFailure("unavailable");
    setError(mediaError?.message || `Media playback failed with code ${mediaError?.code ?? 0}`);
  };

  const enableAnalyser = useCallback(() => {
    setAnalyserNeeds((needs) => needs + 1);
    let released = false;
    return () => {
      if (released) return;
      released = true;
      setAnalyserNeeds((needs) => Math.max(0, needs - 1));
    };
  }, []);

  const handleEnded = () => {
    const element = audioRef.current;
    const duration = element && Number.isFinite(element.duration) ? element.duration : durationSeconds;
    const following = items[items.findIndex((candidate) => candidate.ordinal === ordinal) + 1];
    if (sleepChoiceRef.current === "endOfTrack") {
      if (!following && session && ordinal !== null) persist(session, ordinal, duration ?? 0, duration, "completed");
      expireSleepTimer();
      if (following) selectOrdinal(following.ordinal);
      else stopAtTheEnd();
      wantPlayback(false);
      return;
    }
    if (repeatMode === "one" || (repeatMode === "all" && items.length === 1)) {
      seek(0);
      void playCurrent();
      return;
    }
    if (!following && repeatMode === "all" && items[0]) {
      selectOrdinal(items[0].ordinal);
      return;
    }
    // Only the last track's end finishes the work.
    if (!following && session && ordinal !== null) persist(session, ordinal, duration ?? 0, duration, "completed");
    step(1);
  };

  useEffect(() => {
    if (audioRef.current) audioRef.current.playbackRate = playbackRate;
  }, [elementKey, playable.url, playbackRate]);

  const updateSoundRoom = useCallback((change: (current: SoundRoomSettings) => SoundRoomSettings) => {
    const next = change(soundRoomRef.current);
    soundRoomRef.current = next;
    setSoundRoomSettings(next);
    writeSoundRoom(next);
  }, []);

  const setSound = useCallback((sound: BackgroundSound, change: Partial<BackgroundSoundSetting>) => {
    updateSoundRoom((current) => ({
      ...current,
      sounds: {
        ...current.sounds,
        [sound]: {
          on: change.on ?? current.sounds[sound].on,
          volume: change.volume === undefined ? current.sounds[sound].volume : clampSoundVolume(change.volume),
        },
      },
    }));
  }, [updateSoundRoom]);

  const setBalance = useCallback((balance: number) => {
    updateSoundRoom((current) => ({ ...current, balance: clampVoiceSetting(balance) }));
  }, [updateSoundRoom]);

  const setTone = useCallback((tone: number) => {
    updateSoundRoom((current) => ({ ...current, tone: clampVoiceSetting(tone) }));
  }, [updateSoundRoom]);

  const setEqualizer = useCallback((change: EqualizerChange) => {
    updateSoundRoom((current) => ({ ...current, equalizer: changeEqualizer(current.equalizer, change) }));
  }, [updateSoundRoom]);

  const soundRoom = useMemo<SoundRoomControls>(() => ({
    available: soundRoomUsable,
    settings: soundRoomSettings,
    setSound,
    setBalance,
    setTone,
    changeEqualizer: setEqualizer,
    sleepTimer: sleepTimer.choice,
    sleepRemainingSeconds: sleepTimer.remainingSeconds,
    setSleepTimer: sleepTimer.choose,
  }), [
    setBalance, setEqualizer, setSound, setTone, sleepTimer.choice, sleepTimer.choose, sleepTimer.remainingSeconds,
    soundRoomSettings, soundRoomUsable,
  ]);

  const mutedVolumeRef = useRef(0);
  const toggleVideoMute = videoPlayback?.toggleMute;
  // A volume of 0 reads as muted; unmuting brings back the volume from
  // before. A video keeps its own mute beside its volume.
  const toggleMute = useCallback(() => {
    if (toggleVideoMute) {
      toggleVideoMute();
    } else if (volume > 0) {
      mutedVolumeRef.current = volume;
      setVolume(0);
    } else {
      setVolume(mutedVolumeRef.current > 0 ? mutedVolumeRef.current : 1);
    }
  }, [setVolume, toggleVideoMute, volume]);

  const value = useMemo<MediaPlaybackValue>(() => ({
    session: videoPlayback?.session ?? session,
    playerId: videoPlayback ? videoPlayback.session.id : session && playerId,
    item: videoPlayback?.item ?? item,
    items: videoPlayback?.items ?? items,
    playing: videoPlayback?.playing ?? playing,
    positionSeconds: videoPlayback?.positionSeconds ?? positionSeconds,
    readPosition: videoPlayback ? () => videoPlayback.positionSeconds : readPosition,
    durationSeconds: videoPlayback?.durationSeconds ?? durationSeconds,
    volume: videoPlayback?.volume ?? volume,
    loading: videoPlayback?.loading ?? playable.loading,
    error: videoPlayback?.error ?? error,
    failure: videoPlayback?.failure ?? playable.failure ?? decodeFailure,
    analyser: videoPlayback ? null : engine.analyser,
    enableAnalyser,
    soundRoom,
    playbackRate,
    setPlaybackRate,
    bufferedSeconds: videoPlayback?.bufferedSeconds ?? 0,
    videoDisplay: videoPlayback ? {
      fit: videoPlayback.fit,
      ambient: videoPlayback.ambient,
      fullscreen: videoPlayback.fullscreen,
      subtitles: videoPlayback.subtitles,
      subtitleTrack: videoPlayback.subtitleTrack,
      subtitleError: videoPlayback.subtitleError,
      subtitleStyle: videoPlayback.subtitleStyle,
      controlsVisible: videoPlayback.controlsVisible,
      setFit: videoPlayback.setFit,
      setAmbient: videoPlayback.setAmbient,
      toggleFullscreen: videoPlayback.toggleFullscreen,
      setSubtitle: videoPlayback.setSubtitle,
      setSubtitleStyle: videoPlayback.setSubtitleStyle,
      canEqualize: videoPlayback.canEqualize,
      canPictureInPicture: videoPlayback.canPictureInPicture,
      togglePictureInPicture: videoPlayback.togglePictureInPicture,
    } : null,
    audioDisplay: videoPlayback ? null : audioDisplay,
    publishAudioDisplay,
    openWork,
    openVoiceQueue,
    openAudioSource,
    changeTracks,
    toggle: videoPlayback?.toggle ?? toggle,
    seek: videoPlayback?.seek ?? seek,
    skip: videoPlayback?.skip ?? skip,
    selectOrdinal: videoPlayback?.selectOrdinal ?? selectOrdinal,
    step: videoPlayback?.step ?? step,
    setVolume: videoPlayback?.setVolume ?? setVolume,
    toggleMute,
    setRepeatMode: videoPlayback?.setRepeatMode ?? setRepeatMode,
    setShuffle: videoPlayback?.setShuffle ?? setShuffle,
    close,
    publishVideoPlayback,
    releaseVideoPlayback,
  }), [
    audioDisplay, changeTracks, close, decodeFailure, durationSeconds, enableAnalyser, engine.analyser, error, item, items,
    openAudioSource, openVoiceQueue, openWork, playable.failure, playable.loading, playerId,
    playbackRate, playing, positionSeconds, publishVideoPlayback, readPosition, releaseVideoPlayback, seek, selectOrdinal,
    session,
    setPlaybackRate, setRepeatMode, setShuffle, setVolume, skip, soundRoom, step, toggle, toggleMute, videoPlayback, volume,
  ]);

  const valueRef = useRef(value);
  valueRef.current = value;
  const [listeners] = useState(() => new Set<() => void>());
  const [store] = useState<PlaybackStore>(() => ({
    read: () => valueRef.current,
    subscribe: (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  }));
  // Before the frame is painted, so every part of the page shows one state.
  useLayoutEffect(() => {
    for (const listener of [...listeners]) listener();
  }, [listeners, value]);

  const shortcutSession = videoPlayback?.session ?? session;
  const shortcutStep = videoPlayback?.step ?? step;
  const shortcutToggle = videoPlayback?.toggle ?? toggle;
  const playbackHandlers = useMemo(() => ({
    playPause: () => shortcutToggle(),
    nextTrack: () => shortcutStep(1),
    previousTrack: () => shortcutStep(-1),
    toggleMute,
  }), [shortcutStep, shortcutToggle, toggleMute]);
  useBoundKeys("playback", playbackHandlers, { enabled: Boolean(shortcutSession) });

  return (
    <MediaPlaybackContext.Provider value={value}>
      <PlaybackStoreContext.Provider value={store}>{children}</PlaybackStoreContext.Provider>
      <audio
        key={elementKey}
        ref={audioRef}
        // The media address is another origin than the page's: without CORS the
        // sound room's graph gets silence from a stream (ADR 0028).
        crossOrigin={gateway.audioDelivery === "stream" ? "anonymous" : undefined}
        preload="auto"
        onTimeUpdate={handleTimeUpdate}
        onPlay={handlePlay}
        onPause={handlePause}
        onCanPlay={handlePlaybackReady}
        onSeeked={handlePlaybackReady}
        onEnded={handleEnded}
        onError={handlePlaybackError}
      />
    </MediaPlaybackContext.Provider>
  );
}

/**
 * The whole player, which renders the caller again on every tick of the
 * position: for what shows time. Everything else takes `usePlaybackPart` or
 * `usePlaybackReader`.
 */
export function useMediaPlayback(): MediaPlaybackValue {
  const context = useContext(MediaPlaybackContext);
  if (!context) throw new Error("useMediaPlayback must be used within MediaPlaybackProvider");
  return context;
}

/** Reads the player when something happens, such as a click; never renders the caller again. */
export function usePlaybackReader(): () => MediaPlaybackValue {
  const store = useContext(PlaybackStoreContext);
  if (!store) throw new Error("usePlaybackReader must be used within MediaPlaybackProvider");
  return store.read;
}

/**
 * One part of the player, which renders the caller again only when that part
 * changes; `pick` returns something kept by identity, not a new object.
 */
export function usePlaybackPart<Part>(pick: (playback: MediaPlaybackValue) => Part): Part {
  const store = useContext(PlaybackStoreContext);
  if (!store) throw new Error("usePlaybackPart must be used within MediaPlaybackProvider");
  return useSyncExternalStore(store.subscribe, () => pick(store.read()));
}

/** The player to read parts of, or null outside it: the audio drawer's own window has none. */
export function useOptionalPlaybackStore(): PlaybackStore | null {
  return useContext(PlaybackStoreContext);
}
