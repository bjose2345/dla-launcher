import {
  browserStorage,
  readStoredRecord,
  writeStoredJson,
  type PreferenceStorage,
} from "../../preferences/browserStorage";
import type { AudioPresentation } from "./AudioPlayerState";
import { subtitleRows, type JapaneseScript, type SubtitleView } from "./audioSubtitles";
import type { SubtitleCue } from "./types";

/**
 * The mini player (ADR 0114): a small bar of its own program, above other
 * windows while the launcher is minimized. The page decides when it shows
 * and what it shows; the app starts the program and passes the lines on.
 */
export interface MiniPlayerLabels {
  title: string;
  previous: string;
  play: string;
  pause: string;
  next: string;
  restore: string;
  close: string;
  seek: string;
}

export type MiniPlayerCover =
  /** One of the catalog's small pictures; the app takes any of them before a main one. */
  | { kind: "thumbnail"; url: string }
  | { kind: "catalog"; url: string }
  | { kind: "own"; installationId: string; artworkId: string };

export interface MiniPlayerTrack {
  workTitle: string;
  trackTitle: string;
  trackNumber: number | null;
  trackCount: number | null;
  duration: number | null;
  /** The pictures to try, in order; none for the bar's own mark. */
  covers: MiniPlayerCover[];
}

/** The peaks the bar draws its waveform with. */
export const MINI_PLAYER_WAVEFORM_PEAKS = 96;

/** The subtitle line now showing; no row at all clears it. */
export interface MiniPlayerLine {
  japanese?: string;
  romaji?: string;
  english?: string;
}

export type MiniPlayerMessage =
  | { type: "playback"; playing: boolean; position: number; duration: number | null }
  | ({ type: "line" } & MiniPlayerLine)
  /** The track's waveform, peaks from 0 to 1; without peaks it clears. */
  | { type: "waveform"; peaks?: number[] }
  /** Whether the line can show: subtitles chosen, and there for the track. */
  | { type: "captions"; on: boolean };

export const MINI_PLAYER_COMMANDS = ["playPause", "previous", "next", "restore", "close"] as const;
export type MiniPlayerCommand = (typeof MINI_PLAYER_COMMANDS)[number];

export type MiniPlayerEvent =
  | { kind: "command"; name: MiniPlayerCommand }
  | { kind: "seek"; position: number }
  /** The bar went away without being asked to. */
  | { kind: "ended" }
  /** The bar will not show again until the launcher starts anew. */
  | { kind: "unavailable" }
  | { kind: "minimized"; minimized: boolean };

export interface MiniPlayerView {
  available: boolean;
  running: boolean;
}

/** The app's side, where it has the program: Linux, with the program found. */
export interface MiniPlayerHost {
  readMiniPlayer(): Promise<MiniPlayerView>;
  /**
   * Starts the bar unless it runs, in the launcher's accent (`#rrggbb`) when
   * there is one; `minimize` then minimizes the launcher.
   */
  showMiniPlayer(labels: MiniPlayerLabels, accent: string | null, minimize: boolean): Promise<MiniPlayerView>;
  hideMiniPlayer(): Promise<void>;
  /** Resolves once the track is written, so what follows is for this track. */
  sendMiniPlayerTrack(track: MiniPlayerTrack): Promise<void>;
  sendMiniPlayer(message: MiniPlayerMessage): void;
  /** Whether the app tells `minimized` changes of the main window. */
  watchMinimized(on: boolean): void;
  subscribeMiniPlayer(listener: (event: unknown) => void): () => void;
}

export function readMiniPlayerEvent(value: unknown): MiniPlayerEvent | null {
  if (typeof value !== "object" || value === null) return null;
  const event = value as Record<string, unknown>;
  switch (event.kind) {
    case "command":
      return MINI_PLAYER_COMMANDS.includes(event.name as MiniPlayerCommand)
        ? { kind: "command", name: event.name as MiniPlayerCommand }
        : null;
    case "seek":
      return typeof event.position === "number" && Number.isFinite(event.position) && event.position >= 0
        ? { kind: "seek", position: event.position }
        : null;
    case "minimized":
      return typeof event.minimized === "boolean" ? { kind: "minimized", minimized: event.minimized } : null;
    case "ended":
    case "unavailable":
      return { kind: event.kind };
    default:
      return null;
  }
}

/** The line as the stage shows it: the choice and how Japanese is written. */
export function miniPlayerLine(
  view: SubtitleView,
  script: JapaneseScript,
  main: SubtitleCue | null | undefined,
  japanese: SubtitleCue | null | undefined,
): MiniPlayerLine {
  if (view.choice === "off") return {};
  const line: MiniPlayerLine = {};
  for (const row of subtitleRows(view, script, main, japanese)) {
    if (row.lang === "ja-Latn") line.romaji = row.text;
    else if (row.lang === "ja") {
      line.japanese = row.text;
      if (row.reading) line.romaji = row.reading;
    } else line.english = row.text;
  }
  return line;
}

/**
 * The pictures the bar may show: every small picture of the catalog, in its
 * order, as a related work's card walks them, since the first ones are often
 * gone; then the main pictures, then the cover the user gave the work. The
 * app shows the first that loads, and of the small ones first one it holds.
 */
export function miniPlayerCovers(
  installationId: string,
  presentation: AudioPresentation | null,
): MiniPlayerCover[] {
  const artwork = presentation?.artwork;
  const thumbnails = new Set(artwork?.thumbnailUrls);
  const covers: MiniPlayerCover[] = [...thumbnails].map((url) => ({ kind: "thumbnail", url }));
  for (const url of new Set(artwork?.mainImageUrls)) {
    if (!thumbnails.has(url)) covers.push({ kind: "catalog", url });
  }
  const artworkId = presentation?.coverArtwork;
  if (artworkId) covers.push({ kind: "own", installationId, artworkId });
  return covers;
}

/**
 * The launcher's accent colour as `#rrggbb` in sRGB, as the page draws it;
 * null where it cannot be read. The theme gives it in any CSS colour (OKLCH
 * today), so a pixel drawn with it says what it is.
 */
export function readAccentColor(root: Element = document.documentElement): string | null {
  const value = getComputedStyle(root).getPropertyValue("--color-accent").trim();
  if (!value || typeof CSS === "undefined" || !CSS.supports("color", value)) return null;
  const canvas = document.createElement("canvas");
  canvas.width = 1;
  canvas.height = 1;
  const context = canvas.getContext("2d", { willReadFrequently: true });
  if (!context) return null;
  context.fillStyle = value;
  context.fillRect(0, 0, 1, 1);
  const [red = 0, green = 0, blue = 0, alpha = 0] = context.getImageData(0, 0, 1, 1).data;
  if (alpha === 0) return null;
  return `#${[red, green, blue].map((channel) => channel.toString(16).padStart(2, "0")).join("")}`;
}

export interface MiniPlayerSetting {
  /** The bar shows whenever the launcher is minimized while audio is loaded. */
  whenMinimized: boolean;
}

const STORAGE_KEY = "dla.library.audio-mini-player";

export function readMiniPlayerSetting(storage: PreferenceStorage | undefined = browserStorage()): MiniPlayerSetting {
  return { whenMinimized: readStoredRecord(STORAGE_KEY, storage).whenMinimized === true };
}

export function writeMiniPlayerSetting(
  setting: MiniPlayerSetting,
  storage: PreferenceStorage | undefined = browserStorage(),
): void {
  writeStoredJson(STORAGE_KEY, setting, storage);
}
