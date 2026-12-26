import type { AudioFiles, AudioListEntry, AudioSource } from "./types";

/** What the Tracks tab shows: the work's files, or the player's own list of them. */
export const AUDIO_TRACKS_VIEWS = ["files", "list"] as const;
export type AudioTracksView = (typeof AUDIO_TRACKS_VIEWS)[number];

/** Tracks' lengths in milliseconds by path; null where one cannot be read. */
export type AudioLengths = Readonly<Record<string, number | null>>;

export const NO_LENGTHS: AudioLengths = {};

/** As many as one request asks for: about a screen of rows. */
export const LENGTHS_AT_ONCE = 40;

/** The Tracks tab of a work whose files can be listed (ADR 0117), beside what it lists. */
export interface AudioTracksState {
  playing: AudioSource;
  view: AudioTracksView;
  /** The folders and sets that are open in the files. */
  expanded: string[];
  /** Whole tracks are loaded into memory before they play, so the largest cannot. */
  limited: boolean;
  /** The files, or the list, could not be read. */
  failed: { files: boolean; list: boolean };
}

export interface AudioTracks {
  state: AudioTracksState;
  /** Null while they are read. */
  files: AudioFiles | null;
  list: AudioListEntry[] | null;
  lengths: AudioLengths;
}

export interface AudioTracksActions {
  show: (view: AudioTracksView) => void;
  expand: (folder: string, open: boolean) => void;
  /** Plays a folder, a version, the list or picked tracks, from one of its files where given. */
  play: (source: AudioSource, startAt?: string | null) => void;
  saveList: (paths: string[]) => void;
  /** Reads the lengths of tracks in sight. */
  needLengths: (paths: string[]) => void;
}
