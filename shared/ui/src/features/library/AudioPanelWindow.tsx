import { Pin, SquareArrowDownLeft } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState, type MouseEvent as ReactMouseEvent } from "react";

import { useBoundKeys } from "../../preferences/KeyBindingsProvider";
import { isInteractiveTarget, playerKeyActions } from "../../preferences/keyBindings";
import { usePresentation } from "../../preferences/PresentationProvider";
import {
  AUDIO_PANEL_EDGES,
  EMPTY_AUDIO_PANEL,
  applyAudioPanelPatch,
  type AudioDrawerTab,
  type AudioPanelClient,
  type AudioPanelCommand,
  type AudioPanelState,
} from "./audioPanel";
import { withFolder } from "./audioFiles";
import { withPaths } from "./audioList";
import { VOLUME_STEP } from "./audioPlayer";
import { AudioPlayerPanels } from "./AudioPlayerPage";
import type { AudioTracks, AudioTracksActions } from "./audioTracks";
import type { MadeSubtitlesPanel } from "./AudioTextPanel";
import { DrawerPlaybackProvider, type DrawerPlayback } from "./drawerPlayback";
import type { SoundRoomControls } from "./MediaPlaybackProvider";
import { mediaItemName } from "./mediaSession";
import { giveBackKeys, usePlayerKeys, type PlayerKeyHandlers } from "./playerKeys";
import {
  DEFAULT_SOUND_ROOM,
  clampSoundVolume,
  clampVoiceSetting,
  type BackgroundSound,
  type BackgroundSoundSetting,
  type SoundRoomSettings,
} from "./soundRoom";
import { changeEqualizer, type EqualizerChange } from "./equalizer";
import type { CorrectionsAnswer, SubtitleWord } from "./types";
import type { AudioPictures } from "./useAudioPictures";
import type { LineCorrection } from "./useAudioSubtitles";

const NO_ROOM: NonNullable<AudioPanelState["room"]> = {
  available: false,
  settings: DEFAULT_SOUND_ROOM,
  sleepTimer: "off",
  sleepRemainingSeconds: null,
};

/** A change the listener makes here, shown at once and confirmed by the main window's next part. */
function changedRoom(settings: SoundRoomSettings, command: AudioPanelCommand): SoundRoomSettings {
  switch (command.kind) {
    case "sound": {
      const current = settings.sounds[command.sound];
      return {
        ...settings,
        sounds: {
          ...settings.sounds,
          [command.sound]: {
            on: command.change.on ?? current.on,
            volume: command.change.volume === undefined ? current.volume : clampSoundVolume(command.change.volume),
          },
        },
      };
    }
    case "balance":
      return { ...settings, balance: clampVoiceSetting(command.value) };
    case "tone":
      return { ...settings, tone: clampVoiceSetting(command.value) };
    case "equalizer":
      return { ...settings, equalizer: changeEqualizer(settings.equalizer, command.change) };
    default:
      return settings;
  }
}

/** What the listener just did, as the main window will show it back. */
function expected(state: AudioPanelState, command: AudioPanelCommand): AudioPanelState {
  switch (command.kind) {
    case "tab":
      return { ...state, tab: command.tab };
    case "sound":
    case "balance":
    case "tone":
    case "equalizer":
      return state.room ? { ...state, room: { ...state.room, settings: changedRoom(state.room.settings, command) } } : state;
    case "sleepTimer":
      return state.room ? { ...state, room: { ...state.room, sleepTimer: command.choice } } : state;
    case "picture":
      return { ...state, pictures: { ...state.pictures, choice: command.choice } };
    case "slideshow":
      return { ...state, pictures: { ...state.pictures, slideshow: command.on } };
    case "drift":
      return { ...state, pictures: { ...state.pictures, drift: command.on } };
    case "onTop":
      return { ...state, onTop: command.on };
    case "tracksView":
      return state.tracks ? { ...state, tracks: { ...state.tracks, view: command.view } } : state;
    case "expandFolder":
      return state.tracks
        ? { ...state, tracks: { ...state.tracks, expanded: withFolder(state.tracks.expanded, command) } }
        : state;
    case "saveList":
      return state.list ? { ...state, list: withPaths(state.list, command.paths) } : state;
    default:
      return state;
  }
}

/**
 * The audio player's drawer in a window of its own (ADR 0113): the same
 * tabs as the docked drawer, under a slim header with the work, "Always on
 * top" and the button that docks it again. The main window plays; this one
 * shows what it sends and sends back what the listener does. The window has
 * no frame: the header moves it, and thin grips at its edges resize it.
 */
export function AudioPanelWindow({ client }: { client: AudioPanelClient }) {
  const { t } = usePresentation();
  const [state, setState] = useState<AudioPanelState>(EMPTY_AUDIO_PANEL);

  useEffect(() => {
    let stop: (() => void) | null = null;
    let gone = false;
    void client.subscribeAudioPanelState((patch) => setState((current) => applyAudioPanelPatch(current, patch)))
      .then((unlisten) => {
        if (gone) {
          unlisten();
          return;
        }
        stop = unlisten;
        client.sendAudioPanelCommand({ kind: "ready" });
      }, () => undefined);
    return () => {
      gone = true;
      stop?.();
    };
  }, [client]);

  const send = useCallback((command: AudioPanelCommand) => {
    setState((current) => expected(current, command));
    client.sendAudioPanelCommand(command);
  }, [client]);

  const session = state.session;
  const items = session?.items ?? [];
  const item = items.find((entry) => entry.ordinal === state.track.ordinal) ?? null;
  const title = session?.title ?? "";
  const pinned = state.onTop;

  const roomState = state.room ?? NO_ROOM;
  const soundRoom = useMemo<SoundRoomControls>(() => ({
    ...roomState,
    setSound: (sound: BackgroundSound, change: Partial<BackgroundSoundSetting>) => send({ kind: "sound", sound, change }),
    setBalance: (value: number) => send({ kind: "balance", value }),
    setTone: (value: number) => send({ kind: "tone", value }),
    changeEqualizer: (change: EqualizerChange) => send({ kind: "equalizer", change }),
    setSleepTimer: (choice) => send({ kind: "sleepTimer", choice }),
  }), [roomState, send]);
  const { positionSeconds, durationSeconds, playbackRate } = state.position;
  const playing = state.track.playing;
  const drawer = useMemo<DrawerPlayback>(() => ({
    playing,
    positionSeconds,
    durationSeconds,
    playbackRate,
    soundRoom,
    selectOrdinal: (ordinal: number) => send({ kind: "select", ordinal }),
  }), [durationSeconds, playbackRate, playing, positionSeconds, send, soundRoom]);

  const { tracks: tracksState, files, list, lengths } = state;
  const tracks = useMemo<AudioTracks | null>(
    () => (tracksState ? { state: tracksState, files, list, lengths } : null),
    [files, lengths, list, tracksState],
  );
  const tracksActions = useMemo<AudioTracksActions>(() => ({
    show: (view) => send({ kind: "tracksView", view }),
    expand: (folder, open) => send({ kind: "expandFolder", folder, open }),
    play: (source, startAt = null) => send({ kind: "source", source, startAt }),
    saveList: (paths) => send({ kind: "saveList", paths }),
    needLengths: (paths) => send({ kind: "needLengths", paths }),
  }), [send]);

  const pictureState = state.pictures;
  const pictures = useMemo<AudioPictures>(() => ({
    ...pictureState,
    choose: (choice) => send({ kind: "picture", choice }),
    step: () => undefined,
    setSlideshow: (on) => send({ kind: "slideshow", on }),
    setDrift: (on) => send({ kind: "drift", on }),
  }), [pictureState, send]);

  const textState = state.text;
  const line = state.line;
  const text = useMemo(() => {
    if (!textState) return undefined;
    const made: MadeSubtitlesPanel | null = textState.made
      ? {
          ...textState.made,
          onMake: () => send({ kind: "make", again: false }),
          onPause: () => send({ kind: "pauseMaking" }),
          onResume: () => send({ kind: "resumeMaking" }),
          onCancel: () => send({ kind: "cancelMaking" }),
          onTranslateAgain: () => send({ kind: "translateAgain" }),
        }
      : null;
    return {
      lines: textState.lines,
      showing: line,
      onSeek: (startMs: number) => send({ kind: "seekLine", startMs }),
      otherVersion: textState.otherVersion,
      pack: textState.pack,
      onGetPack: (corrections: CorrectionsAnswer | null) => send({ kind: "getPack", corrections }),
      made,
      source: textState.source,
      corrections: textState.corrections,
      onCorrect: (request: LineCorrection) => send({ kind: "correctLine", request }),
      onCloseNote: () => send({ kind: "closeCorrectionsNote" }),
      words: textState.words,
      onSaveWords: (words: SubtitleWord[]) => send({ kind: "saveWords", words }),
    };
  }, [line, send, textState]);

  const open = session !== null;
  const playbackKeys = useMemo(() => ({
    playPause: () => send({ kind: "playPause" }),
    nextTrack: () => send({ kind: "step", direction: 1 }),
    previousTrack: () => send({ kind: "step", direction: -1 }),
    toggleMute: () => send({ kind: "mute" }),
  }), [send]);
  useBoundKeys("playback", playbackKeys, { enabled: open });
  const captions = state.track.captions;
  const audioKeys = useMemo(() => ({
    audioTogglePanel: () => send({ kind: "dock" }),
  }), [send]);
  useBoundKeys("audio", audioKeys, { enabled: open });
  const playerKeys = useMemo<PlayerKeyHandlers>(() => ({
    ...Object.fromEntries(playerKeyActions
      .filter((action) => action !== "Fullscreen")
      .map((action) => [action, () => send({ kind: "playerKey", action })])),
    Subtitles: captions ? () => send({ kind: "subtitles" }) : undefined,
  }), [captions, send]);
  usePlayerKeys("audio", playerKeys, {
    enabled: open,
    onSeekTenth: (tenth) => send({ kind: "seekTenth", tenth }),
  });

  // The wheel over the header turns the volume, as anywhere on the audio
  // page; over the tabs it scrolls them.
  const headerRef = useRef<HTMLElement>(null);
  useEffect(() => {
    const header = headerRef.current;
    if (!header) return undefined;
    const onWheel = (event: WheelEvent) => {
      if (event.deltaY === 0 || isInteractiveTarget(event.target)) return;
      event.preventDefault();
      client.sendAudioPanelCommand({ kind: "volume", delta: event.deltaY < 0 ? VOLUME_STEP : -VOLUME_STEP });
    };
    header.addEventListener("wheel", onWheel, { passive: false });
    return () => header.removeEventListener("wheel", onWheel);
  }, [client]);

  const pinLabel = t("media.panel.onTop");
  const dockLabel = t("media.panel.dock");
  // A second press of a double click starts nothing: a framed window would
  // maximize, which this one never does.
  const move = (event: ReactMouseEvent<HTMLElement>) => {
    if (event.button !== 0 || event.detail > 1 || isInteractiveTarget(event.target)) return;
    event.preventDefault();
    client.startMove();
  };

  return (
    <main className="audio-panel-window" data-ready={open ? "" : undefined} onPointerDownCapture={giveBackKeys}>
      {AUDIO_PANEL_EDGES.map((edge) => (
        <div
          key={edge}
          className="audio-panel-window-grip"
          data-edge={edge}
          aria-hidden="true"
          onMouseDown={(event) => {
            if (event.button !== 0) return;
            event.preventDefault();
            client.startResize(edge);
          }}
        />
      ))}
      <header ref={headerRef} className="audio-panel-window-header" onMouseDown={move}>
        <div className="audio-panel-window-title">
          <strong title={title}>{title}</strong>
          <small>{item ? mediaItemName(item) : null}</small>
        </div>
        <button
          className="audio-player-stage-button"
          type="button"
          aria-label={pinLabel}
          aria-pressed={pinned}
          title={pinLabel}
          onClick={() => send({ kind: "onTop", on: !pinned })}
        >
          <Pin aria-hidden="true" />
        </button>
        <button
          className="audio-player-stage-button"
          type="button"
          aria-label={dockLabel}
          title={dockLabel}
          onClick={() => send({ kind: "dock" })}
        >
          <SquareArrowDownLeft aria-hidden="true" />
        </button>
      </header>
      {state.problem ? <div className="app-callout" role="alert">{state.problem}</div> : null}
      {open ? (
        <DrawerPlaybackProvider value={drawer}>
          <AudioPlayerPanels
            items={items}
            item={item}
            current
            tab={state.tab}
            onTab={(next: AudioDrawerTab) => send({ kind: "tab", tab: next })}
            tracks={tracks}
            tracksActions={tracksActions}
            pictures={{
              pictures,
              thumbnailUrl: (relativePath: string) => client.installationImageUrl(session.installationId, relativePath),
              title,
              work: session.artwork ?? undefined,
              cover: session.cover,
            }}
            text={text}
          />
        </DrawerPlaybackProvider>
      ) : null}
    </main>
  );
}
