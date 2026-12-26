import type { MessageKey } from "../../i18n/catalogs";
import { isTooLargeToPlay, sameAudioSource } from "./audioSource";
import type { AudioFile, AudioFiles, AudioFileSet, AudioFolder, AudioListEntry, AudioSource } from "./types";

interface Place {
  key: string;
  level: number;
  position: number;
  siblings: number;
}

export type AudioFilesRow = Place & (
  | { kind: "folder"; name: string; folder: AudioFolder; expanded: boolean }
  /** Tracks that play together and are no folder's own list; `expanded` is null where their folders list them. */
  | { kind: "set"; set: AudioFileSet; expanded: boolean | null }
  | {
      kind: "file";
      name: string;
      file: AudioFile;
      /** What a track plays in, and the row of that; null for other files. */
      source: AudioSource | null;
      group: string | null;
      /** Its place in a list without folders. */
      number: number | null;
    }
  | { kind: "unlisted"; count: number }
);

export function parentFolder(path: string): string {
  const at = path.lastIndexOf("/");
  return at < 0 ? "" : path.slice(0, at);
}

function lastName(path: string): string {
  return path.slice(path.lastIndexOf("/") + 1);
}

/** The folder of a file and those around it, below the folder all is in. */
function foldersAround(path: string, root: string): string[] {
  const folders: string[] = [];
  for (let folder = parentFolder(path); folder !== "" && folder !== root; folder = parentFolder(folder)) {
    folders.unshift(folder);
  }
  return folders;
}

/** A key no path can be: a path has no empty part. */
function setKey({ folder, source }: AudioFileSet): string {
  return `${folder}//${source.kind === "version"
    ? [source.of.format, source.of.plain, source.of.trial, source.of.quality].join("/")
    : source.kind}`;
}

/** What is open at first: the way to the track that plays. */
export function openedAround(files: AudioFiles, track: string | null): string[] {
  if (track === null) return [];
  const set = files.sets.find((candidate) => candidate.own && candidate.tracks.includes(track));
  return [...foldersAround(track, files.root), ...(set ? [setKey(set)] : [])];
}

/** The expanded folders after one opened or closed. */
export function withFolder(
  expanded: readonly string[],
  { folder, open }: { folder: string; open: boolean },
): string[] {
  const others = expanded.filter((other) => other !== folder);
  return open ? [...others, folder] : others;
}

function folderSource(folder: string): AudioSource {
  return folder === "" ? { kind: "topFolder" } : { kind: "folder", of: folder };
}

/** The folder of a work that has all its audio in one, or null. */
function onlyAudioFolder(files: AudioFiles): string | null {
  let only: string | null = null;
  for (const file of files.files) {
    if (file.kind !== "audio") continue;
    const folder = parentFolder(file.path);
    if (only !== null && folder !== only) return null;
    only = folder;
  }
  return only;
}

/**
 * The rows that show: what plays all of a folder, then folders, then files,
 * each folder's own below it while it is open. A work with one folder of
 * audio is just that folder's tracks. `expanded` null opens everything.
 */
export function audioFilesRows(files: AudioFiles, expanded: readonly string[] | null): AudioFilesRow[] {
  const folders = new Map<string, AudioFolder[]>();
  const own = new Map<string, AudioFile[]>();
  const sets = new Map<string, AudioFileSet[]>();
  const open = expanded && new Set(expanded);
  const isOpen = (key: string) => open === null || open.has(key);
  const add = <T,>(map: Map<string, T[]>, key: string, value: T) => {
    const list = map.get(key);
    if (list) list.push(value);
    else map.set(key, [value]);
  };
  const flat = onlyAudioFolder(files);
  let root: AudioFolder | undefined;
  for (const folder of files.folders) {
    if (folder.path === files.root) root = folder;
    else if (flat === null) add(folders, parentFolder(folder.path), folder);
  }
  for (const file of files.files) {
    if (flat === null || file.kind === "audio") add(own, parentFolder(file.path), file);
  }
  for (const set of files.sets) add(sets, set.folder, set);

  const rows: AudioFilesRow[] = [];
  const listFiles = (
    listed: AudioFile[],
    place: (key: string) => Place,
    source: AudioSource,
    group: string,
    numbered: boolean,
  ) => {
    listed.forEach((file, at) => {
      const audio = file.kind === "audio";
      rows.push({
        ...place(file.path), kind: "file", name: lastName(file.path), file,
        source: audio ? source : null,
        group: audio ? group : null,
        number: numbered && audio ? at + 1 : null,
      });
    });
  };
  const list = (path: string, level: number, unlisted: number) => {
    const inside = folders.get(path) ?? [];
    const here = sets.get(path) ?? [];
    const versions = here.filter((set) => set.own);
    const listed = own.get(path) ?? [];
    const inVersions = new Set(versions.flatMap((set) => set.tracks));
    const loose = listed.filter((file) => !inVersions.has(file.path));
    const siblings = here.length + inside.length + loose.length + (unlisted > 0 ? 1 : 0);
    let position = 0;
    const place = (key: string) => ({ key, level, position: position += 1, siblings });
    for (const set of here) {
      if (!set.own) rows.push({ ...place(setKey(set)), kind: "set", set, expanded: null });
    }
    for (const folder of inside) {
      const expandedNow = isOpen(folder.path);
      rows.push({
        ...place(folder.path), kind: "folder", name: lastName(folder.path), folder, expanded: expandedNow,
      });
      if (expandedNow) list(folder.path, level + 1, folder.unlisted);
    }
    for (const set of versions) {
      const key = setKey(set);
      const expandedNow = isOpen(key);
      rows.push({ ...place(key), kind: "set", set, expanded: expandedNow });
      if (!expandedNow) continue;
      const tracks = new Set(set.tracks);
      const members = listed.filter((file) => tracks.has(file.path));
      let at = 0;
      listFiles(
        members,
        (track) => ({ key: track, level: level + 1, position: at += 1, siblings: members.length }),
        set.source, key, flat !== null,
      );
    }
    listFiles(loose, place, folderSource(path), path, flat !== null);
    if (unlisted > 0) rows.push({ ...place(`${path}/`), kind: "unlisted", count: unlisted });
  };
  if (flat === null) list(files.root, 1, root?.unlisted ?? 0);
  else list(flat, 1, 0);
  return rows;
}

/** All tracks of a work in the order the tree has them. */
export function audioInTreeOrder(files: AudioFiles): string[] {
  return audioFilesRows(files, null).flatMap((row) =>
    row.kind === "file" && row.file.kind === "audio" ? [row.file.path] : []);
}

/** The tracks each folder plays. */
export function playedByFolder(files: AudioFiles): Map<string, string[]> {
  const played = new Map(files.folders.map((folder) => [folder.path, [...folder.plays]]));
  const own = new Set(files.folders.filter((folder) => folder.plays.length === 0).map((folder) => folder.path));
  for (const file of files.files) {
    const folder = parentFolder(file.path);
    if (file.kind === "audio" && own.has(folder)) played.get(folder)!.push(file.path);
  }
  return played;
}

/** What a set of tracks is called: its version, and that it is all of a folder where its files are spread. */
export function audioSetName(set: AudioFileSet, t: (key: MessageKey) => string): string {
  const { source } = set;
  return [
    set.own ? null : t("media.source.allTracks"),
    ...(source.kind === "version"
      ? [
          source.of.format.toUpperCase(),
          source.of.plain ? t("media.source.plain") : null,
          source.of.quality,
          source.of.trial ? t("media.source.trial") : null,
        ]
      : []),
  ].filter(Boolean).join(" · ");
}

/** Whether `source` is what plays, also where the launcher picked it. */
export function isWhatPlays(files: AudioFiles, playing: AudioSource, source: AudioSource): boolean {
  return sameAudioSource(playing, source)
    || (playing.kind === "automatic" && files.automatic !== null && sameAudioSource(files.automatic, source));
}

/** What a folder or set of the listing plays as, or null where it cannot. */
function playable(files: AudioFiles, source: AudioSource, limited: boolean): AudioFolder | AudioFileSet | null {
  const path = source.kind === "folder" ? source.of : source.kind === "topFolder" ? "" : null;
  const found = path === null
    ? files.sets.find((set) => sameAudioSource(set.source, source))
    : files.folders.find((folder) => folder.path === path);
  return found && playsWhole(found, limited) ? found : null;
}

export function playsWhole(
  { tracks, largestTrackBytes }: AudioFolder | AudioFileSet,
  limited: boolean,
): boolean {
  return (typeof tracks === "number" ? tracks : tracks.length) > 0 && !isTooLargeToPlay(largestTrackBytes, limited);
}

/** Whether what is asked for, from a file of its own where one is given, can play. */
export function canPlayAudio(
  { files, list, limited }: { files: AudioFiles | null; list: AudioListEntry[] | null; limited: boolean },
  source: AudioSource,
  startAt: string | null,
): boolean {
  if (source.kind === "list") {
    return list?.some((entry) => !entry.missing && (startAt === null || entry.path === startAt)) === true;
  }
  if (!files) return false;
  const isTrack = (path: string) => files.files.some((file) =>
    file.kind === "audio" && file.path === path && !isTooLargeToPlay(file.sizeBytes, limited));
  if (source.kind === "picked") {
    const tracks = new Set(files.files.flatMap((file) =>
      file.kind === "audio" && !isTooLargeToPlay(file.sizeBytes, limited) ? [file.path] : []));
    return source.of.length > 0 && source.of.every((path) => tracks.has(path));
  }
  const plays = playable(files, source, limited);
  if (!plays) return false;
  if (startAt === null) return true;
  return isTrack(startAt)
    && ("own" in plays ? plays.tracks.includes(startAt) : parentFolder(startAt) === plays.path);
}
