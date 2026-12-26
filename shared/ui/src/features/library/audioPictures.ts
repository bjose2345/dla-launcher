import {
  browserStorage,
  readStoredRecord,
  readStoredText,
  writeStoredJson,
  writeStoredText,
  type PreferenceStorage,
} from "../../preferences/browserStorage";

/**
 * The audio page's picture and side panel (ADR 0109). A picture is one of
 * the work's own image files by its path in the work, or null for the
 * cover. The panel's place is kept for every work; the picture, the
 * slideshow and "Move slowly" for each work.
 */
export type PictureChoice = string | null;

export interface AudioPictureSettings {
  picture: PictureChoice;
  slideshow: boolean;
  /** "Move slowly": the picture fills the stage and drifts while the work plays. */
  drift: boolean;
}

/** How long each picture stays while "Change every 30 s" is on. */
export const SLIDESHOW_SECONDS = 30;

export interface PictureSize {
  width: number;
  height: number;
}

/**
 * How a picture sits in its box: filling it, whole over its own blur, or,
 * while "Move slowly" is on, filling it and zooming gently or drifting along
 * the side that filling cuts, from its top or left end and back.
 */
export type StageFit =
  | { kind: "fill" | "whole" | "zoom" }
  | { kind: "drift"; axis: "x" | "y"; seconds: number };

/** Filling may cut up to this share of a picture; a picture that would lose more shows whole. */
export const MOST_CUT_WHEN_FILLED = 0.25;
/** A drifting picture moves its box's own length in this many seconds... */
const DRIFT_SECONDS_PER_BOX = 30;
/** ...and takes at least this long one way, so a short drift does not swing to and fro. */
const SHORTEST_DRIFT_SECONDS = 20;

export function stageFit(picture: PictureSize | null, box: PictureSize | null, moving: boolean): StageFit {
  const cut = cutWhenFilled(picture, box);
  if (!cut || cut.share <= MOST_CUT_WHEN_FILLED) return { kind: moving ? "zoom" : "fill" };
  if (!moving) return { kind: "whole" };
  const travel = cut.share / (1 - cut.share);
  const seconds = Math.max(SHORTEST_DRIFT_SECONDS, Math.round(travel * DRIFT_SECONDS_PER_BOX * 10) / 10);
  return { kind: "drift", axis: cut.axis, seconds };
}

/** The share of the picture that filling the box hides, and the side it is hidden on. */
function cutWhenFilled(picture: PictureSize | null, box: PictureSize | null): { axis: "x" | "y"; share: number } | null {
  if (!picture || !box || picture.width <= 0 || picture.height <= 0 || box.width <= 0 || box.height <= 0) {
    return null;
  }
  const ratio = (picture.width / picture.height) / (box.width / box.height);
  return ratio < 1 ? { axis: "y", share: 1 - ratio } : { axis: "x", share: 1 - 1 / ratio };
}

const PANEL_STORAGE_KEY = "dla.library.audio-panel";
const PICTURE_STORAGE_PREFIX = "dla-launcher:audio-picture:v1";

export function readAudioPanelHidden(storage: PreferenceStorage | undefined = browserStorage()): boolean {
  return readStoredText(PANEL_STORAGE_KEY, storage) === "hidden";
}

export function writeAudioPanelHidden(hidden: boolean, storage: PreferenceStorage | undefined = browserStorage()): void {
  writeStoredText(PANEL_STORAGE_KEY, hidden ? "hidden" : "shown", storage);
}

export function readAudioPictures(
  installationId: string,
  storage: PreferenceStorage | undefined = browserStorage(),
): AudioPictureSettings {
  const stored = readStoredRecord(pictureKey(installationId), storage);
  return {
    picture: typeof stored.picture === "string" && stored.picture.length > 0 ? stored.picture : null,
    slideshow: stored.slideshow === true,
    drift: stored.drift === true,
  };
}

export function writeAudioPictures(
  installationId: string,
  settings: AudioPictureSettings,
  storage: PreferenceStorage | undefined = browserStorage(),
): void {
  writeStoredJson(pictureKey(installationId), settings, storage);
}

/** The cover first, then the work's pictures in their listed order. */
export function pictureChoices(paths: readonly string[]): PictureChoice[] {
  return [null, ...paths];
}

/** A kept choice the work no longer has falls back to the cover. */
export function knownPicture(choice: PictureChoice, paths: readonly string[]): PictureChoice {
  return choice !== null && paths.includes(choice) ? choice : null;
}

/** The choice before or after `current`, round from the last to the first. */
export function stepPicture(choices: readonly PictureChoice[], current: PictureChoice, direction: -1 | 1): PictureChoice {
  if (choices.length === 0) return null;
  const at = Math.max(0, choices.indexOf(current));
  return choices[(at + direction + choices.length) % choices.length] ?? null;
}

function pictureKey(installationId: string): string {
  return `${PICTURE_STORAGE_PREFIX}:${installationId}`;
}
