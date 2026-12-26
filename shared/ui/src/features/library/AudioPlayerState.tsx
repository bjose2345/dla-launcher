import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";

import {
  readAudioPanelCommand,
  type AudioDrawerTab,
  type AudioPanelArtwork,
  type AudioPanelCommand,
  type AudioPanelHost,
  type AudioPanelState,
} from "./audioPanel";
import {
  hasRomaji,
  nextSubtitleChoice,
  subtitleChoices,
  subtitleSource,
  subtitleView,
  textLines,
  textView,
  type AudioSubtitleSetting,
  type JapaneseScript,
  type SubtitleChoice,
  type SubtitleSource,
  type SubtitleView,
  type TextLine,
} from "./audioSubtitles";
import { NO_LENGTHS, type AudioTracks, type AudioTracksActions } from "./audioTracks";
import type { MadeSubtitlesPanel } from "./AudioTextPanel";
import { useMediaPlayback, usePlaybackReader, type SoundRoomControls } from "./MediaPlaybackProvider";
import { seekToTenth, usePlaybackKeyHandlers } from "./playerKeys";
import type {
  AudioSubtitles,
  CorrectionsAnswer,
  LibraryGateway,
  MediaSessionItem,
  SubtitleWord,
} from "./types";
import { useAudioPictures, type AudioPictures } from "./useAudioPictures";
import {
  useAudioSubtitlePack,
  useAudioSubtitles,
  useAudioSubtitleSetting,
  useMadeSubtitles,
  useSessionHasSubtitles,
  useShowingCues,
  useSubtitleCorrections,
  useSubtitleWords,
  type LineCorrection,
  type LineCorrections,
  type MadeSubtitles,
  type SubtitlePackOffer,
  type SubtitleWords,
} from "./useAudioSubtitles";
import { useAudioTracks, type AudioTracksGateway } from "./useAudioTracks";

export type AudioPlayerStateGateway = AudioTracksGateway & Pick<
  LibraryGateway,
  | "readAudioSubtitles"
  | "readAudioSubtitlePack"
  | "fetchAudioSubtitlePack"
  | "correctAudioSubtitles"
  | "settleSubtitleCorrections"
  | "readMadeSubtitles"
  | "makeAudioSubtitles"
  | "pauseMadeSubtitles"
  | "resumeMadeSubtitles"
  | "cancelMadeSubtitles"
  | "translateMadeSubtitlesAgain"
  | "readSubtitleWords"
  | "saveSubtitleWords"
  | "subscribeMadeSubtitles"
  | "listInstallationImages"
>;

/** How the work looks in the drawer's window: given by the audio page, which knows the work. */
export interface AudioPresentation {
  title: string;
  artwork: AudioPanelArtwork | null;
  cover: string | null;
  /** The artwork the user gave a work outside the catalog, `cover`'s source. */
  coverArtwork: string | null;
}

/**
 * The audio player's state above the routes (ADR 0113): the subtitle line
 * and the Text tab, the subtitle pack and made subtitles, the picture and
 * the drawer's tab, for the work the player plays. One source for the
 * stage, the docked drawer and the drawer's own window. It is read only
 * while something shows it: the audio page, or the drawer's window.
 */
export interface AudioPlayerState {
  /** The work it is for, or null while nothing shows it. */
  installationId: string | null;
  sessionId: string | null;
  items: MediaSessionItem[];
  item: MediaSessionItem | null;
  /** The work's files and the player's list, for the Tracks tab; null where they cannot be listed. */
  tracks: AudioTracks | null;
  tracksActions: AudioTracksActions;
  subtitles: AudioSubtitles;
  otherVersion: boolean;
  /** A track of this session has shown it has subtitles: the Text tab stays from then on. */
  hasSubtitles: boolean;
  packOffer: SubtitlePackOffer | null;
  packGettable: boolean;
  getPack: (corrections: CorrectionsAnswer | null) => void;
  made: MadeSubtitles;
  makeOffered: boolean;
  makeAgain: boolean;
  madePanel: MadeSubtitlesPanel | null;
  setting: AudioSubtitleSetting;
  chooseSubtitles: (choice: SubtitleChoice) => void;
  chooseScript: (script: JapaneseScript) => void;
  /** The next subtitle choice, as the key C gives it. */
  nextSubtitles: () => void;
  subtitleOptions: SubtitleChoice[];
  scriptOffered: boolean;
  subtitleLine: SubtitleView;
  showingText: number;
  showingJapanese: number;
  lines: TextLine[];
  /** The line of `lines` showing, or -1. */
  showingLine: number;
  source: SubtitleSource | null;
  /** The player's corrections; null where lines cannot be corrected. */
  corrections: LineCorrections | null;
  correctLine: (request: LineCorrection) => void;
  closeCorrectionsNote: () => void;
  /** The work's word list; null where the app keeps none. */
  words: SubtitleWords | null;
  saveWords: (words: SubtitleWord[]) => void;
  seekToLine: (startMs: number) => void;
  pictures: AudioPictures;
  tab: AudioDrawerTab;
  setTab: (tab: AudioDrawerTab) => void;
  detached: boolean;
  /** Null where the drawer cannot have a window of its own. */
  detach: ((presentation: AudioPresentation) => void) | null;
  dock: () => void;
  /** Shows the state while the returned function is not called; `closely` follows the line every frame. */
  watch: (closely: boolean) => () => void;
  describe: (presentation: AudioPresentation) => void;
  /** How the audio page last described the work of this session. */
  presentation: AudioPresentation | null;
}

const AudioPlayerStateContext = createContext<AudioPlayerState | null>(null);

const NO_ITEMS: MediaSessionItem[] = [];

export function AudioPlayerStateProvider({
  gateway,
  panel,
  children,
}: {
  gateway: AudioPlayerStateGateway;
  /** The drawer's own window, where the app can open one. */
  panel?: AudioPanelHost;
  children: ReactNode;
}) {
  const playback = useMediaPlayback();
  const player = usePlaybackReader();
  const audioSession = playback.videoDisplay ? null : playback.session;
  const [watchers, setWatchers] = useState({ any: 0, closely: 0 });
  const [detachedSession, setDetachedSession] = useState<string | null>(null);
  const playerId = audioSession && playback.playerId;
  const detached = detachedSession !== null && detachedSession === playerId;
  const active = audioSession !== null && (watchers.any > 0 || detached);
  const installationId = active ? audioSession.installationId : null;
  const sessionId = active ? audioSession.id : null;

  const watch = useCallback((closely: boolean) => {
    setWatchers((current) => ({ any: current.any + 1, closely: current.closely + (closely ? 1 : 0) }));
    let released = false;
    return () => {
      if (released) return;
      released = true;
      setWatchers((current) => ({
        any: Math.max(0, current.any - 1),
        closely: Math.max(0, current.closely - (closely ? 1 : 0)),
      }));
    };
  }, []);

  const items = useSameItems(active ? playback.items : NO_ITEMS);
  const item = active ? playback.item : null;
  const index = item ? items.findIndex((candidate) => candidate.ordinal === item.ordinal) : -1;
  const nextItem = index >= 0 && items.length > 1 ? items[(index + 1) % items.length] ?? null : null;
  const playingOrdinal = item?.ordinal ?? null;
  const subtitles = useAudioSubtitles(gateway, sessionId, playingOrdinal, nextItem?.ordinal ?? null);
  const subtitlePack = useAudioSubtitlePack(gateway, sessionId, playingOrdinal);
  const otherVersion = subtitles.otherVersion === true;
  const hasSubtitles = useSessionHasSubtitles(sessionId, subtitles.tracks.length > 0 || otherVersion);
  const packOffer = subtitlePack.offer;
  const packGettable = packOffer === "offer" || packOffer === "unavailable";
  const made = useMadeSubtitles(gateway, installationId, sessionId, playingOrdinal);
  const madeState = made.view?.state ?? null;
  const trackMade = subtitles.made === true || subtitles.tracks.some((track) => track.origin === "made");
  // The pack wins: Make is offered only when the member can get no pack.
  // Once a request is done, a track of another folder is still to be made.
  const makeOffered =
    sessionId !== null
    && made.view?.speechReady === true
    && (madeState === null || (madeState === "ready" && !trackMade))
    && subtitles.tracks.length === 0
    && !otherVersion
    && (packOffer === null || packOffer === "refused" || packOffer === "signedOut");
  const makeAgain = madeState === "ready" && trackMade && !packGettable;
  const { make, pause, resume, cancel, translateAgain } = made;
  const { words, saveWords } = useSubtitleWords(gateway, installationId);
  const madeView = made.view;
  const madeFailed = made.failed;
  const madePanel = useMemo<MadeSubtitlesPanel | null>(
    () => madeView && (makeOffered || madeState !== null || madeFailed)
      ? {
          view: madeView,
          offer: makeOffered,
          failed: madeFailed,
          onMake: () => make(false),
          onPause: pause,
          onResume: resume,
          onCancel: cancel,
          onTranslateAgain: translateAgain,
        }
      : null,
    [cancel, madeFailed, madeState, madeView, make, makeOffered, pause, resume, translateAgain],
  );

  const { setting, choose: chooseSubtitles, chooseScript } = useAudioSubtitleSetting();
  const subtitleOptions = useMemo(() => subtitleChoices(subtitles.tracks), [subtitles.tracks]);
  const scriptOffered = useMemo(() => hasRomaji(subtitles.tracks), [subtitles.tracks]);
  const subtitleLine = useMemo(() => subtitleView(setting, subtitles.tracks), [setting, subtitles.tracks]);
  const subtitleText = useMemo(() => textView(setting, subtitles.tracks), [setting, subtitles.tracks]);
  const lines = useMemo(
    () => textLines(subtitleText, setting.script, subtitles.tracks),
    [setting.script, subtitleText, subtitles.tracks],
  );
  const cueLists = useMemo(
    () => [subtitleText.main?.cues ?? [], subtitleText.japanese?.cues ?? [], lines],
    [lines, subtitleText],
  );
  const [showingText = -1, showingJapanese = -1, showingLine = -1] = useShowingCues(
    cueLists,
    playback.readPosition,
    active && (watchers.closely > 0 || detached) && playback.playing,
    playback.positionSeconds,
  );
  const madeWith = subtitles.madeWith ?? madeView?.speechModel ?? null;
  const source = useMemo(() => subtitleSource(subtitleText, madeWith), [madeWith, subtitleText]);
  const {
    corrections,
    correct: correctLine,
    closeNote: closeCorrectionsNote,
  } = useSubtitleCorrections(gateway, sessionId, playingOrdinal, subtitles);
  const seekToLine = useCallback((startMs: number) => player().seek(startMs / 1_000), [player]);
  const subtitleChoice = subtitleLine.choice;
  const nextSubtitles = useCallback(() => {
    if (subtitleOptions.length > 0) chooseSubtitles(nextSubtitleChoice(subtitleOptions, subtitleChoice));
  }, [chooseSubtitles, subtitleChoice, subtitleOptions]);

  const pictures = useAudioPictures(gateway, installationId, active && playback.playing);

  // The drawer opens on Tracks for each work played and keeps its tab while
  // that lasts, docked or not, whichever of the work's audio plays.
  const [kept, setKept] = useState<{ sessionId: string | null; tab: AudioDrawerTab }>({ sessionId: null, tab: "tracks" });
  const tab = kept.sessionId === playerId ? kept.tab : "tracks";
  const setTab = useCallback(
    (next: AudioDrawerTab) => setKept({ sessionId: playerId, tab: next }),
    [playerId],
  );
  const { tracks, actions: tracksActions } = useAudioTracks(
    gateway,
    active && audioSession.kind === "work" ? audioSession.installationId : null,
    playerId,
    item,
    tab === "tracks",
  );
  const [presentation, setPresentation] = useState<{ sessionId: string; value: AudioPresentation } | null>(null);
  const describe = useCallback((value: AudioPresentation) => {
    if (playerId === null) return;
    setPresentation((current) =>
      current?.sessionId === playerId
        && current.value.title === value.title
        && current.value.cover === value.cover
        && current.value.coverArtwork === value.coverArtwork
        && current.value.artwork?.code === value.artwork?.code
        ? current
        : { sessionId: playerId, value });
  }, [playerId]);
  const shownPresentation = presentation?.sessionId === playerId ? presentation.value : null;

  const [onTop, setOnTop] = useState(false);
  const detachRequestRef = useRef(0);
  const detach = useCallback((value: AudioPresentation) => {
    if (!panel || playerId === null) return;
    describe(value);
    const request = detachRequestRef.current + 1;
    detachRequestRef.current = request;
    void panel.openAudioPanel(value.title).then((view) => {
      if (detachRequestRef.current !== request) return;
      setOnTop(view.onTop);
      setDetachedSession(playerId);
    }, () => undefined);
  }, [playerId, describe, panel]);
  const dock = useCallback(() => {
    detachRequestRef.current += 1;
    setDetachedSession(null);
    void panel?.closeAudioPanel().catch(() => undefined);
  }, [panel]);

  // A page of the main window that starts finds no drawer window of its own,
  // so one left from before (a reload) goes.
  useEffect(() => {
    void panel?.closeAudioPanel().catch(() => undefined);
  }, [panel]);

  // The window lasts as long as the work it was opened for plays.
  useEffect(() => {
    if (detachedSession !== null && detachedSession !== playerId) dock();
  }, [playerId, detachedSession, dock]);

  useEffect(() => {
    if (!panel) return undefined;
    return panel.subscribeAudioPanelClosed(() => {
      detachRequestRef.current += 1;
      setDetachedSession(null);
    });
  }, [panel]);

  const parts = useAudioPanelParts({
    audioSession: active ? audioSession : null,
    presentation: shownPresentation,
    tracks,
    problem: playback.error,
    items,
    item,
    playing: playback.playing,
    captions: subtitleOptions.length > 0,
    positionSeconds: playback.positionSeconds,
    durationSeconds: playback.durationSeconds,
    playbackRate: playback.playbackRate,
    room: playback.soundRoom,
    pictures,
    text: hasSubtitles || packOffer || madePanel
      ? { lines, otherVersion, pack: packOffer, made: madePanel, source, corrections, words }
      : null,
    line: showingLine,
    tab,
    onTop,
  });
  usePublishedParts(detached ? panel : undefined, parts);

  const volumeRef = useRef(playback.volume);
  volumeRef.current = playback.volume;
  const playerKeys = usePlaybackKeyHandlers(player);
  const commandRef = useRef<(command: AudioPanelCommand) => void>(() => undefined);
  commandRef.current = (command) => {
    if (!detached || !panel) return;
    const room = playback.soundRoom;
    switch (command.kind) {
      case "ready":
        panel.sendAudioPanelState(parts);
        return;
      case "dock":
        dock();
        return;
      case "tab":
        setTab(command.tab);
        return;
      case "select":
        if (items.some((entry) => entry.ordinal === command.ordinal)) playback.selectOrdinal(command.ordinal);
        return;
      case "source":
        tracksActions.play(command.source, command.startAt);
        return;
      case "tracksView":
        tracksActions.show(command.view);
        return;
      case "expandFolder":
        tracksActions.expand(command.folder, command.open);
        return;
      case "saveList":
        tracksActions.saveList(command.paths);
        return;
      case "needLengths":
        tracksActions.needLengths(command.paths);
        return;
      case "seekLine":
        seekToLine(command.startMs);
        return;
      case "playPause":
        playback.toggle();
        return;
      case "step":
        playback.step(command.direction);
        return;
      case "mute":
        playback.toggleMute();
        return;
      case "volume":
        playback.setVolume(volumeRef.current + command.delta);
        return;
      case "playerKey":
        playerKeys[command.action]?.();
        return;
      case "seekTenth":
        seekToTenth(playback, command.tenth);
        return;
      case "subtitles":
        nextSubtitles();
        return;
      case "sound":
        room.setSound(command.sound, command.change);
        return;
      case "balance":
        room.setBalance(command.value);
        return;
      case "tone":
        room.setTone(command.value);
        return;
      case "equalizer":
        room.changeEqualizer(command.change);
        return;
      case "sleepTimer":
        room.setSleepTimer(command.choice);
        return;
      case "picture":
        pictures.choose(command.choice);
        return;
      case "slideshow":
        pictures.setSlideshow(command.on);
        return;
      case "drift":
        pictures.setDrift(command.on);
        return;
      case "onTop":
        setOnTop(command.on);
        void panel.setAudioPanelOnTop(command.on).then((view) => setOnTop(view.onTop), () => setOnTop(!command.on));
        return;
      case "getPack":
        subtitlePack.get(command.corrections);
        return;
      case "correctLine":
        correctLine(command.request);
        return;
      case "closeCorrectionsNote":
        closeCorrectionsNote();
        return;
      case "make":
        make(command.again);
        return;
      case "translateAgain":
        translateAgain();
        return;
      case "saveWords":
        saveWords(command.words);
        return;
      case "pauseMaking":
        pause();
        return;
      case "resumeMaking":
        resume();
        return;
      case "cancelMaking":
        cancel();
        return;
    }
  };
  useEffect(() => {
    if (!panel) return undefined;
    return panel.subscribeAudioPanelCommands((value) => {
      const command = readAudioPanelCommand(value);
      if (command) commandRef.current(command);
    });
  }, [panel]);

  const value = useMemo<AudioPlayerState>(() => ({
    installationId,
    sessionId,
    items,
    item,
    tracks,
    tracksActions,
    subtitles,
    otherVersion,
    hasSubtitles,
    packOffer,
    packGettable,
    getPack: subtitlePack.get,
    made,
    makeOffered,
    makeAgain,
    madePanel,
    setting,
    chooseSubtitles,
    chooseScript,
    nextSubtitles,
    subtitleOptions,
    scriptOffered,
    subtitleLine,
    showingText,
    showingJapanese,
    lines,
    showingLine,
    source,
    corrections,
    correctLine,
    closeCorrectionsNote,
    words,
    saveWords,
    seekToLine,
    pictures,
    tab,
    setTab,
    detached,
    detach: panel ? detach : null,
    dock,
    watch,
    describe,
    presentation: shownPresentation,
  }), [
    chooseScript, chooseSubtitles, closeCorrectionsNote, correctLine, corrections, describe, detach, detached, dock, hasSubtitles, installationId, item, items, lines,
    madePanel, made, makeAgain, makeOffered, nextSubtitles, otherVersion, packGettable, packOffer, panel, pictures,
    scriptOffered, seekToLine, sessionId, setting, showingJapanese, showingLine, showingText,
    shownPresentation, source, subtitleLine,
    saveWords, subtitleOptions, subtitlePack.get, subtitles, tab, tracks, tracksActions, watch, words,
  ]);

  return <AudioPlayerStateContext.Provider value={value}>{children}</AudioPlayerStateContext.Provider>;
}

export function useAudioPlayerState(): AudioPlayerState {
  const context = useContext(AudioPlayerStateContext);
  if (!context) throw new Error("useAudioPlayerState must be used within AudioPlayerStateProvider");
  return context;
}

interface PartSources {
  audioSession: { id: string; installationId: string } | null;
  presentation: AudioPresentation | null;
  tracks: AudioTracks | null;
  problem: string;
  items: MediaSessionItem[];
  item: MediaSessionItem | null;
  playing: boolean;
  captions: boolean;
  positionSeconds: number;
  durationSeconds: number | null;
  playbackRate: number;
  room: SoundRoomControls;
  pictures: AudioPictures;
  text: {
    lines: TextLine[];
    otherVersion: boolean;
    pack: SubtitlePackOffer | null;
    made: MadeSubtitlesPanel | null;
    source: SubtitleSource | null;
    corrections: LineCorrections | null;
    words: SubtitleWords | null;
  } | null;
  line: number;
  tab: AudioDrawerTab;
  onTop: boolean;
}

/** The drawer window's state in parts, each a new object only when what it holds changes. */
function useAudioPanelParts(source: PartSources): AudioPanelState {
  const { audioSession, presentation, items } = source;
  const session = useMemo<AudioPanelState["session"]>(() => audioSession
    ? {
        sessionId: audioSession.id,
        installationId: audioSession.installationId,
        title: presentation?.title ?? "",
        artwork: presentation?.artwork ?? null,
        cover: presentation?.cover ?? null,
        items,
      }
    : null, [audioSession, items, presentation]);
  const ordinal = source.item?.ordinal ?? null;
  const track = useMemo(
    () => ({ ordinal, playing: source.playing, captions: source.captions }),
    [ordinal, source.captions, source.playing],
  );
  const position = useMemo(() => ({
    positionSeconds: source.positionSeconds,
    durationSeconds: source.durationSeconds,
    playbackRate: source.playbackRate,
  }), [source.durationSeconds, source.playbackRate, source.positionSeconds]);
  const { available, settings, sleepTimer, sleepRemainingSeconds } = source.room;
  const room = useMemo(
    () => ({ available, settings, sleepTimer, sleepRemainingSeconds }),
    [available, settings, sleepRemainingSeconds, sleepTimer],
  );
  const { images, choice, slideshow, drift } = source.pictures;
  const pictures = useMemo(() => ({ images, choice, slideshow, drift }), [choice, drift, images, slideshow]);
  const lines = source.text?.lines;
  const otherVersion = source.text?.otherVersion ?? false;
  const pack = source.text?.pack ?? null;
  const madePanel = source.text?.made ?? null;
  const from = source.text?.source ?? null;
  const corrections = source.text?.corrections ?? null;
  const words = source.text?.words ?? null;
  const hasText = source.text !== null;
  const made = useMemo(() => madePanel
    ? { view: madePanel.view, offer: madePanel.offer, failed: madePanel.failed }
    : null, [madePanel]);
  const text = useMemo<AudioPanelState["text"]>(
    () => hasText ? { lines: lines ?? [], otherVersion, pack, made, source: from, corrections, words } : null,
    [corrections, from, hasText, lines, made, otherVersion, pack, words],
  );
  const { tracks } = source;
  return useMemo(() => ({
    session,
    tracks: tracks?.state ?? null,
    files: tracks?.files ?? null,
    list: tracks?.list ?? null,
    lengths: tracks?.lengths ?? NO_LENGTHS,
    problem: source.problem,
    track,
    position,
    room,
    pictures,
    text,
    line: source.line,
    tab: source.tab,
    onTop: source.onTop,
  }), [pictures, position, room, session, source.line, source.onTop, source.problem, source.tab, text, track, tracks]);
}

/**
 * The same list while its tracks stay the same: the player's session, and so
 * its list, is a new object each time it saves the listener's progress.
 */
function useSameItems(items: MediaSessionItem[]): MediaSessionItem[] {
  const keptRef = useRef(items);
  const kept = keptRef.current;
  if (kept !== items && (kept.length !== items.length || kept.some((entry, at) => !sameItem(entry, items[at])))) {
    keptRef.current = items;
  }
  return keptRef.current;
}

function sameItem(left: MediaSessionItem, right: MediaSessionItem | undefined): boolean {
  return right !== undefined
    && left.ordinal === right.ordinal
    && left.installationId === right.installationId
    && left.relativePath === right.relativePath
    && left.workCode === right.workCode
    && left.mediaType === right.mediaType
    && left.sizeBytes === right.sizeBytes
    && left.discNumber === right.discNumber
    && left.trackNumber === right.trackNumber
    && left.bonus === right.bonus;
}

/** Sends each part to the drawer's window when it changes, while the window is open. */
function usePublishedParts(panel: AudioPanelHost | undefined, parts: AudioPanelState) {
  const sentRef = useRef<Partial<AudioPanelState>>({});
  useEffect(() => {
    if (!panel) {
      sentRef.current = {};
      return;
    }
    const sent = sentRef.current;
    const patch: Partial<AudioPanelState> = {};
    let changed = false;
    for (const key of Object.keys(parts) as (keyof AudioPanelState)[]) {
      if (sent[key] === parts[key]) continue;
      (patch as Record<string, unknown>)[key] = parts[key];
      changed = true;
    }
    sentRef.current = { ...parts };
    if (changed) panel.sendAudioPanelState(patch);
  }, [panel, parts]);
}
