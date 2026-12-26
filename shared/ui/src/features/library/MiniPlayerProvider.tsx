import { useQuery } from "@tanstack/react-query";
import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { usePresentation } from "../../preferences/PresentationProvider";
import { useAudioPlayerState } from "./AudioPlayerState";
import { useMediaPlayback } from "./MediaPlaybackProvider";
import { mediaItemName } from "./mediaSession";
import {
  MINI_PLAYER_WAVEFORM_PEAKS,
  miniPlayerCovers,
  miniPlayerLine,
  readAccentColor,
  readMiniPlayerEvent,
  readMiniPlayerSetting,
  writeMiniPlayerSetting,
  type MiniPlayerCover,
  type MiniPlayerEvent,
  type MiniPlayerHost,
  type MiniPlayerLabels,
  type MiniPlayerTrack,
} from "./miniPlayer";
import { resampleWaveformPeaks, trackWaveformQuery } from "./TrackWaveform";
import type { LibraryGateway } from "./types";

/** How often the bar hears the position while playing, at most. */
const POSITION_INTERVAL_MS = 250;

export interface MiniPlayerControls {
  /** Audio is loaded and the app can show the bar. */
  available: boolean;
  /** Shows the bar and minimizes the launcher. */
  open: () => void;
  whenMinimized: boolean;
  setWhenMinimized: (on: boolean) => void;
}

const MiniPlayerContext = createContext<MiniPlayerControls | null>(null);

/** The audio player's page, as the app's router has it. */
export interface MiniPlayerPlayerPage {
  /** Whether the player page of this work is the page shown. */
  shows: (installationId: string) => boolean;
  open: (installationId: string) => void;
}

type MiniPlayerProps = {
  host?: MiniPlayerHost;
  /** Where the bar's waveform is read from, as the audio page reads it. */
  gateway: Pick<LibraryGateway, "readAudioWaveform">;
  /** Where the bar's restore takes the listener. */
  playerPage?: MiniPlayerPlayerPage;
  children: ReactNode;
};

const NO_COVERS = "[]";
const NO_TRACK = { ordinal: -1, installationId: "", relativePath: "" };

/** The bottom bar's mini player controls, or null where the app has none. */
export function useMiniPlayer(): MiniPlayerControls | null {
  return useContext(MiniPlayerContext);
}

/**
 * The mini player (ADR 0114): shown by the bottom bar's button, or whenever
 * the launcher is minimized with "Show mini player when minimized" on, while
 * audio is loaded; ended by restoring the launcher, by the bar's own close
 * until the next minimize, and with the session. The bar's restore also
 * opens the player page.
 */
export function MiniPlayerProvider({ host, ...props }: MiniPlayerProps) {
  return host ? <MiniPlayerRelay host={host} {...props} /> : <>{props.children}</>;
}

function MiniPlayerRelay({ host, gateway, playerPage, children }: MiniPlayerProps & { host: MiniPlayerHost }) {
  const { t } = usePresentation();
  const playback = useMediaPlayback();
  const audio = useAudioPlayerState();
  const { session, item, items, playing, positionSeconds, durationSeconds } = playback;
  const playerId = session && session.action === "play_audio" && !playback.videoDisplay ? playback.playerId : null;

  const [available, setAvailable] = useState(false);
  useEffect(() => {
    let live = true;
    host.readMiniPlayer().then((view) => {
      if (live) setAvailable(view.available);
    }, () => undefined);
    return () => {
      live = false;
    };
  }, [host]);

  const [whenMinimized, setWhenMinimizedState] = useState(() => readMiniPlayerSetting().whenMinimized);
  const setWhenMinimized = useCallback((on: boolean) => {
    setWhenMinimizedState(on);
    writeMiniPlayerSetting({ whenMinimized: on });
  }, []);

  /** The work playing when the button asked for the bar. */
  const [requested, setRequested] = useState<string | null>(null);
  /** Closed by the listener, or gone by itself: away until the next minimize or press. */
  const [dismissed, setDismissed] = useState(false);
  const [minimized, setMinimized] = useState(false);
  const loaded = available && playerId !== null;
  const byButton = requested !== null && requested === playerId;
  const wanted = loaded && !dismissed && (byButton || (whenMinimized && minimized));
  const watching = loaded && (whenMinimized || byButton);

  useEffect(() => {
    if (!watching) return undefined;
    host.watchMinimized(true);
    return () => {
      host.watchMinimized(false);
      setMinimized(false);
    };
  }, [host, watching]);

  const labels = useMemo<MiniPlayerLabels>(() => ({
    title: t("media.miniPlayer.open"),
    previous: t("media.previous"),
    play: t("media.play"),
    pause: t("media.pause"),
    next: t("media.next"),
    restore: t("media.miniPlayer.restore"),
    close: t("media.miniPlayer.close"),
    seek: t("media.seek"),
  }), [t]);
  const labelsRef = useRef(labels);
  labelsRef.current = labels;
  const minimizeRef = useRef(false);
  const [running, setRunning] = useState(false);
  // A page that starts finds no bar of its own, so one left from before (a
  // reload) goes with the first pass. A bar follows its session's tracks;
  // while the launcher is minimized no other work can start.
  useEffect(() => {
    if (!wanted) {
      minimizeRef.current = false;
      setRunning(false);
      void host.hideMiniPlayer().catch(() => undefined);
      return undefined;
    }
    let live = true;
    const minimize = minimizeRef.current;
    minimizeRef.current = false;
    host.showMiniPlayer(labelsRef.current, readAccentColor(), minimize).then((view) => {
      if (!live) return;
      setRunning(view.running);
      if (!view.available) setAvailable(false);
    }, () => undefined);
    return () => {
      live = false;
    };
  }, [host, wanted]);

  const open = useCallback(() => {
    if (!playerId) return;
    minimizeRef.current = true;
    setDismissed(false);
    setRequested(playerId);
  }, [playerId]);

  const { watch } = audio;
  useEffect(() => (running ? watch(true) : undefined), [running, watch]);

  const index = item ? items.findIndex((candidate) => candidate.ordinal === item.ordinal) : -1;
  const presentation = audio.presentation;
  const installationId = session?.installationId ?? null;
  // Each saved position brings a new session object with new items, so the
  // track is kept by its values: the bar hears of a track once.
  const coversKey = installationId ? JSON.stringify(miniPlayerCovers(installationId, presentation)) : NO_COVERS;
  const covers = useMemo(() => JSON.parse(coversKey) as MiniPlayerCover[], [coversKey]);
  const workTitle = presentation?.title ?? "";
  const hasItem = item !== null;
  const trackTitle = item ? mediaItemName(item) : "";
  const trackCount = items.length;
  const track = useMemo<MiniPlayerTrack | null>(() => running && hasItem ? {
    workTitle,
    trackTitle,
    trackNumber: index >= 0 ? index + 1 : null,
    trackCount: trackCount > 0 ? trackCount : null,
    duration: null,
    covers,
  } : null, [covers, hasItem, index, running, trackCount, trackTitle, workTitle]);

  const [sentTrack, setSentTrack] = useState<MiniPlayerTrack | null>(null);
  useEffect(() => {
    if (!track) {
      setSentTrack(null);
      return undefined;
    }
    let live = true;
    const sent = () => {
      if (live) setSentTrack(track);
    };
    host.sendMiniPlayerTrack(track).then(sent, sent);
    return () => {
      live = false;
    };
  }, [host, track]);
  const ready = track !== null && sentTrack === track;

  const lastPlaybackRef = useRef<{ at: number; playing: boolean; duration: number | null; track: MiniPlayerTrack | null }>(
    { at: 0, playing: false, duration: null, track: null },
  );
  useEffect(() => {
    if (!ready) return undefined;
    const send = () => {
      lastPlaybackRef.current = { at: Date.now(), playing, duration: durationSeconds, track: sentTrack };
      host.sendMiniPlayer({ type: "playback", playing, position: positionSeconds, duration: durationSeconds });
    };
    const last = lastPlaybackRef.current;
    const waited = Date.now() - last.at;
    if (last.track !== sentTrack || last.playing !== playing || last.duration !== durationSeconds
      || waited >= POSITION_INTERVAL_MS) {
      send();
      return undefined;
    }
    const timer = window.setTimeout(send, POSITION_INTERVAL_MS - waited);
    return () => window.clearTimeout(timer);
  }, [durationSeconds, host, playing, positionSeconds, ready, sentTrack]);

  const view = audio.subtitleLine;
  const { japanese, romaji, english } = miniPlayerLine(
    view,
    audio.setting.script,
    view.main?.cues[audio.showingText],
    view.japanese?.cues[audio.showingJapanese],
  );
  useEffect(() => {
    if (!ready) return;
    host.sendMiniPlayer({
      type: "line",
      ...(japanese === undefined ? {} : { japanese }),
      ...(romaji === undefined ? {} : { romaji }),
      ...(english === undefined ? {} : { english }),
    });
  }, [english, host, japanese, ready, romaji]);

  const waveform = useQuery({
    ...trackWaveformQuery(gateway, session?.id ?? "", item ?? NO_TRACK),
    enabled: running && session !== null && item !== null,
  });
  const waveformPeaks = waveform.data?.peaks;
  const peaks = useMemo(
    () => (waveformPeaks && waveformPeaks.length > 0
      ? resampleWaveformPeaks(waveformPeaks, MINI_PLAYER_WAVEFORM_PEAKS)
      : null),
    [waveformPeaks],
  );
  useEffect(() => {
    if (ready && peaks) host.sendMiniPlayer({ type: "waveform", peaks });
  }, [host, peaks, ready]);

  const captions = audio.subtitleLine.choice !== "off";
  // On change, and to each bar anew.
  const captionsSentRef = useRef<boolean | null>(null);
  useEffect(() => {
    if (!running) captionsSentRef.current = null;
  }, [running]);
  useEffect(() => {
    if (!ready || captionsSentRef.current === captions) return;
    captionsSentRef.current = captions;
    host.sendMiniPlayer({ type: "captions", on: captions });
  }, [captions, host, ready]);

  const handleRef = useRef<(event: MiniPlayerEvent) => void>(() => undefined);
  handleRef.current = (event) => {
    switch (event.kind) {
      case "minimized":
        setMinimized(event.minimized);
        if (!event.minimized) {
          setRequested(null);
          setDismissed(false);
        }
        return;
      case "seek":
        if (running) playback.seek(event.position);
        return;
      case "ended":
        setRequested(null);
        setDismissed(true);
        return;
      case "unavailable":
        setAvailable(false);
        return;
      case "command":
        break;
    }
    switch (event.name) {
      case "playPause":
        if (running) playback.toggle();
        return;
      case "previous":
      case "next":
        if (running) playback.step(event.name === "next" ? 1 : -1);
        return;
      case "restore":
        setRequested(null);
        setDismissed(false);
        if (installationId && playerPage && !playerPage.shows(installationId)) playerPage.open(installationId);
        return;
      case "close":
        setRequested(null);
        setDismissed(true);
        return;
    }
  };
  useEffect(() => host.subscribeMiniPlayer((value) => {
    const event = readMiniPlayerEvent(value);
    if (event) handleRef.current(event);
  }), [host]);

  const controls = useMemo<MiniPlayerControls>(
    () => ({ available: loaded, open, whenMinimized, setWhenMinimized }),
    [loaded, open, setWhenMinimized, whenMinimized],
  );
  return <MiniPlayerContext.Provider value={controls}>{children}</MiniPlayerContext.Provider>;
}
