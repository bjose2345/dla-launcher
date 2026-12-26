import { playerKeyActions, type PlayerKeyAction } from "../../preferences/keyBindings";
import type { PictureChoice } from "./audioPictures";
import type { SubtitleSource, TextLine } from "./audioSubtitles";
import {
  BACKGROUND_SOUNDS,
  SLEEP_TIMER_CHOICES,
  type BackgroundSound,
  type BackgroundSoundSetting,
  type SleepTimerChoice,
  type SoundRoomSettings,
} from "./soundRoom";
import { readEqualizerChange, type EqualizerChange } from "./equalizer";
import { readAudioPaths, readAudioSource } from "./audioSource";
import {
  AUDIO_TRACKS_VIEWS,
  NO_LENGTHS,
  type AudioLengths,
  type AudioTracksState,
  type AudioTracksView,
} from "./audioTracks";
import type {
  AudioFiles,
  AudioListEntry,
  AudioSource,
  CorrectionsAnswer,
  InstallationImage,
  MadeSubtitlesView,
  MediaSessionItem,
  SubtitleLineChange,
  SubtitleWord,
} from "./types";
import { readSubtitleWords } from "./subtitleWords";
import type { LineCorrection, LineCorrections, SubtitlePackOffer, SubtitleWords } from "./useAudioSubtitles";

/**
 * The audio player's drawer in a window of its own (ADR 0113). The main
 * window keeps the player, the sound room and the line tracking, and sends
 * the drawer's window what the drawer shows, part by part as each changes;
 * the drawer's window sends back what the listener does.
 */
export const AUDIO_DRAWER_TABS = ["tracks", "text", "soundRoom", "pictures"] as const;
export type AudioDrawerTab = (typeof AUDIO_DRAWER_TABS)[number];

/** The cover the catalog knows for the work, as the artwork tiles read it. */
export interface AudioPanelArtwork {
  code: string;
  mainImageUrls: string[];
  thumbnailUrls: string[];
}

export interface AudioPanelText {
  lines: TextLine[];
  otherVersion: boolean;
  pack: SubtitlePackOffer | null;
  made: {
    view: MadeSubtitlesView | null;
    offer: boolean;
    failed: boolean;
  } | null;
  source: SubtitleSource | null;
  corrections: LineCorrections | null;
  words: SubtitleWords | null;
}

/** Everything the drawer's window shows, in the parts the main window sends. */
export interface AudioPanelState {
  session: {
    sessionId: string;
    installationId: string;
    title: string;
    artwork: AudioPanelArtwork | null;
    cover: string | null;
    items: MediaSessionItem[];
  } | null;
  /** The Tracks tab, and in parts of their own what it lists; null where the files cannot be listed. */
  tracks: AudioTracksState | null;
  files: AudioFiles | null;
  list: AudioListEntry[] | null;
  lengths: AudioLengths;
  /** Why the player could not do what was asked, as the audio page says it. */
  problem: string;
  /** `captions`: the track has subtitles to choose from, so C changes them. */
  track: { ordinal: number | null; playing: boolean; captions: boolean };
  /** As often as the player reports time, a few times a second. */
  position: { positionSeconds: number; durationSeconds: number | null; playbackRate: number };
  room: {
    available: boolean;
    settings: SoundRoomSettings;
    sleepTimer: SleepTimerChoice;
    sleepRemainingSeconds: number | null;
  } | null;
  pictures: { images: InstallationImage[]; choice: PictureChoice; slideshow: boolean; drift: boolean };
  text: AudioPanelText | null;
  /** The line showing in the Text tab, or -1. */
  line: number;
  tab: AudioDrawerTab;
  onTop: boolean;
}

export type AudioPanelPatch = Partial<AudioPanelState>;

export const AUDIO_PANEL_PARTS = [
  "session", "tracks", "files", "list", "lengths", "problem", "track", "position", "room", "pictures", "text", "line", "tab", "onTop",
] as const satisfies readonly (keyof AudioPanelState)[];

export const EMPTY_AUDIO_PANEL: AudioPanelState = {
  session: null,
  tracks: null,
  files: null,
  list: null,
  lengths: NO_LENGTHS,
  problem: "",
  track: { ordinal: null, playing: false, captions: false },
  position: { positionSeconds: 0, durationSeconds: null, playbackRate: 1 },
  room: null,
  pictures: { images: [], choice: null, slideshow: false, drift: false },
  text: null,
  line: -1,
  tab: "tracks",
  onTop: false,
};

export type AudioPanelCommand =
  | { kind: "ready" }
  | { kind: "dock" }
  | { kind: "tab"; tab: AudioDrawerTab }
  | { kind: "select"; ordinal: number }
  /** `startAt`: the file of what plays to begin at. */
  | { kind: "source"; source: AudioSource; startAt: string | null }
  | { kind: "tracksView"; view: AudioTracksView }
  | { kind: "expandFolder"; folder: string; open: boolean }
  | { kind: "saveList"; paths: string[] }
  | { kind: "needLengths"; paths: string[] }
  | { kind: "seekLine"; startMs: number }
  | { kind: "playPause" }
  | { kind: "step"; direction: -1 | 1 }
  | { kind: "mute" }
  | { kind: "volume"; delta: number }
  /** A key of the player's pressed in the drawer's window (ADR 0128). */
  | { kind: "playerKey"; action: PlayerKeyAction }
  | { kind: "seekTenth"; tenth: number }
  | { kind: "subtitles" }
  | { kind: "sound"; sound: BackgroundSound; change: Partial<BackgroundSoundSetting> }
  | { kind: "balance"; value: number }
  | { kind: "tone"; value: number }
  | { kind: "equalizer"; change: EqualizerChange }
  | { kind: "sleepTimer"; choice: SleepTimerChoice }
  | { kind: "picture"; choice: PictureChoice }
  | { kind: "slideshow"; on: boolean }
  | { kind: "drift"; on: boolean }
  | { kind: "onTop"; on: boolean }
  | { kind: "getPack"; corrections: CorrectionsAnswer | null }
  | { kind: "correctLine"; request: LineCorrection }
  | { kind: "closeCorrectionsNote" }
  | { kind: "make"; again: boolean }
  | { kind: "pauseMaking" }
  | { kind: "resumeMaking" }
  | { kind: "cancelMaking" }
  | { kind: "translateAgain" }
  | { kind: "saveWords"; words: SubtitleWord[] };

export interface AudioPanelView {
  onTop: boolean;
}

/** The main window's side of the drawer's window. */
export interface AudioPanelHost {
  /** Opens the drawer's window with the work's title, or brings the open one forward. */
  openAudioPanel(title: string): Promise<AudioPanelView>;
  closeAudioPanel(): Promise<void>;
  setAudioPanelOnTop(onTop: boolean): Promise<AudioPanelView>;
  sendAudioPanelState(patch: AudioPanelPatch): void;
  /** What the drawer's window sends, unread: `readAudioPanelCommand` reads it. */
  subscribeAudioPanelCommands(listener: (command: unknown) => void): () => void;
  /** The drawer's window closed, by the listener or by the launcher. */
  subscribeAudioPanelClosed(listener: () => void): () => void;
}

/** An edge or corner of the drawer's window, which has no frame of its own to grab. */
export const AUDIO_PANEL_EDGES = [
  "north", "south", "east", "west", "northEast", "northWest", "southEast", "southWest",
] as const;
export type AudioPanelEdge = (typeof AUDIO_PANEL_EDGES)[number];

/** The drawer window's side. */
export interface AudioPanelClient {
  /** Resolves once the window hears the main window, so asking for the state cannot be missed. */
  subscribeAudioPanelState(listener: (patch: unknown) => void): Promise<() => void>;
  sendAudioPanelCommand(command: AudioPanelCommand): void;
  /** Hands the window to the window manager to move while the pressed button is held. */
  startMove(): void;
  /** Hands the window to the window manager to resize from that edge while the pressed button is held. */
  startResize(edge: AudioPanelEdge): void;
  /** A thumbnail of one of the work's pictures, as the main window's drawer shows it. */
  installationImageUrl(installationId: string, relativePath: string): string;
}

const SIMPLE_COMMANDS = new Set([
  "ready", "dock", "playPause", "mute", "subtitles", "closeCorrectionsNote", "pauseMaking", "resumeMaking", "cancelMaking",
  "translateAgain",
]);

function finite(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value);
}

function readLineCorrection(value: unknown): LineCorrection | null {
  if (typeof value !== "object" || value === null) return null;
  const { id, sessionId, ordinal, changes } = value as Record<string, unknown>;
  if (typeof id !== "string" || typeof sessionId !== "string" || !Number.isSafeInteger(ordinal)) return null;
  if (!Array.isArray(changes) || changes.length === 0 || changes.length > 2) return null;
  const read: SubtitleLineChange[] = [];
  for (const change of changes as unknown[]) {
    if (typeof change !== "object" || change === null) return null;
    const { language, startMs, was, text } = change as Record<string, unknown>;
    if (language !== "ja" && language !== "en") return null;
    if (!Number.isSafeInteger(startMs) || (startMs as number) < 0) return null;
    if ((was !== null && typeof was !== "string") || (text !== null && typeof text !== "string")) return null;
    read.push({ language, startMs: startMs as number, was, text });
  }
  return { id, sessionId, ordinal: ordinal as number, changes: read };
}

/** A command from the drawer's window, or null for anything else. */
export function readAudioPanelCommand(value: unknown): AudioPanelCommand | null {
  if (typeof value !== "object" || value === null) return null;
  const command = value as Record<string, unknown>;
  const kind = command.kind;
  if (typeof kind !== "string") return null;
  if (SIMPLE_COMMANDS.has(kind)) return { kind } as AudioPanelCommand;
  switch (kind) {
    case "tab":
      return AUDIO_DRAWER_TABS.includes(command.tab as AudioDrawerTab)
        ? { kind, tab: command.tab as AudioDrawerTab }
        : null;
    case "select":
      return Number.isSafeInteger(command.ordinal) ? { kind, ordinal: command.ordinal as number } : null;
    case "source": {
      const source = readAudioSource(command.source);
      const startAt = command.startAt ?? null;
      return source && (startAt === null || typeof startAt === "string") ? { kind, source, startAt } : null;
    }
    case "tracksView":
      return AUDIO_TRACKS_VIEWS.includes(command.view as AudioTracksView)
        ? { kind, view: command.view as AudioTracksView }
        : null;
    case "saveList":
    case "needLengths": {
      const paths = readAudioPaths(command.paths);
      return paths && { kind, paths };
    }
    case "expandFolder":
      return typeof command.folder === "string" && command.folder !== "" && typeof command.open === "boolean"
        ? { kind, folder: command.folder, open: command.open }
        : null;
    case "seekLine":
      return finite(command.startMs) && command.startMs >= 0 ? { kind, startMs: command.startMs } : null;
    case "step":
      return command.direction === -1 || command.direction === 1 ? { kind, direction: command.direction } : null;
    case "playerKey":
      return playerKeyActions.includes(command.action as PlayerKeyAction)
        ? { kind, action: command.action as PlayerKeyAction }
        : null;
    case "seekTenth":
      return Number.isInteger(command.tenth) && (command.tenth as number) >= 0 && (command.tenth as number) <= 9
        ? { kind, tenth: command.tenth as number }
        : null;
    case "volume":
      return finite(command.delta) ? { kind, delta: Math.max(-1, Math.min(1, command.delta)) } : null;
    case "balance":
    case "tone":
      return finite(command.value) ? { kind, value: command.value } : null;
    case "sound": {
      if (!BACKGROUND_SOUNDS.includes(command.sound as BackgroundSound)) return null;
      const raw = typeof command.change === "object" && command.change !== null
        ? command.change as Record<string, unknown>
        : {};
      const change: Partial<BackgroundSoundSetting> = {};
      if (typeof raw.on === "boolean") change.on = raw.on;
      if (finite(raw.volume)) change.volume = raw.volume;
      return Object.keys(change).length > 0 ? { kind, sound: command.sound as BackgroundSound, change } : null;
    }
    case "equalizer": {
      const change = readEqualizerChange(command.change);
      return change && { kind, change };
    }
    case "sleepTimer":
      return SLEEP_TIMER_CHOICES.includes(command.choice as SleepTimerChoice)
        ? { kind, choice: command.choice as SleepTimerChoice }
        : null;
    case "picture":
      return command.choice === null || typeof command.choice === "string"
        ? { kind, choice: command.choice as PictureChoice }
        : null;
    case "slideshow":
    case "drift":
    case "onTop":
      return typeof command.on === "boolean" ? { kind, on: command.on } : null;
    case "getPack": {
      const answer = command.corrections;
      return { kind, corrections: answer === "keep" || answer === "replace" ? answer : null };
    }
    case "correctLine": {
      const request = readLineCorrection(command.request);
      return request && { kind, request };
    }
    case "saveWords": {
      const words = readSubtitleWords(command.words);
      return words && { kind, words };
    }
    case "make":
      return { kind, again: command.again === true };
    default:
      return null;
  }
}

/** The state with the parts the main window sent; anything else in the message is left out. */
export function applyAudioPanelPatch(state: AudioPanelState, patch: unknown): AudioPanelState {
  if (typeof patch !== "object" || patch === null) return state;
  const parts = patch as Record<string, unknown>;
  let next = state;
  for (const part of AUDIO_PANEL_PARTS) {
    if (!(part in parts) || parts[part] === undefined) continue;
    if (next === state) next = { ...state };
    (next as unknown as Record<string, unknown>)[part] = parts[part];
  }
  return next;
}
