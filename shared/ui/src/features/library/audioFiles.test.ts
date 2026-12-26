import { describe, expect, it } from "vitest";

import {
  audioFilesRows,
  audioInTreeOrder,
  audioSetName,
  canPlayAudio,
  openedAround,
  playedByFolder,
  withFolder,
} from "./audioFiles";
import { LARGEST_LOADED_TRACK_BYTES } from "./audioSource";
import type { AudioFiles, AudioFileSet, AudioFolder, AudioSource } from "./types";

function folder(path: string, change: Partial<AudioFolder> = {}): AudioFolder {
  return {
    path,
    tracks: 1,
    plays: [],
    sizeBytes: 10,
    largestTrackBytes: 10,
    lossless: false,
    audio: 1,
    files: 1,
    totalBytes: 10,
    unlisted: 0,
    ...change,
  };
}

function version(of: string | null, format: string, own: boolean, tracks: string[], change = {}): AudioFileSet {
  return {
    folder: of ?? "",
    source: { kind: "version", of: { folder: of, format, plain: false, quality: "", trial: false, ...change } },
    own,
    tracks,
    sizeBytes: 10,
    largestTrackBytes: 10,
    lossless: false,
  };
}

const audio = (path: string) => ({ path, kind: "audio" as const, sizeBytes: 10 });

const FILES: AudioFiles = {
  root: "work",
  complete: true,
  sets: [],
  automatic: { kind: "folder", of: "work/a" },
  folders: [
    folder("work", { unlisted: 4 }),
    folder("work/a"),
    folder("work/a/b", { unlisted: 2 }),
    folder("work/c", { tracks: 0 }),
  ],
  files: [
    audio("work/a/1.mp3"),
    audio("work/a/b/2.mp3"),
    { path: "work/readme.txt", kind: "text", sizeBytes: 10 },
  ],
};

const MIXED: AudioFiles = {
  ...FILES,
  folders: [folder("work"), folder("work/a"), folder("work/b")],
  files: ["work/a/1.mp3", "work/a/1.wav", "work/a/2.mp3", "work/b/3.mp3"].map(audio),
  sets: [
    version("work/a", "mp3", true, ["work/a/1.mp3", "work/a/2.mp3"]),
    version("work/a", "wav", true, ["work/a/1.wav"]),
    { ...version("work", "mp3", false, ["work/a/1.mp3", "work/a/2.mp3", "work/b/3.mp3"]), source: { kind: "automatic" } },
  ],
};

const names = (files: AudioFiles, expanded: string[]) => audioFilesRows(files, expanded).map((row) =>
  `${row.level} ${row.kind === "unlisted" ? `+${row.count}` : row.kind === "set" ? audioSetName(row.set, (key) => key) : row.name} ${row.position}/${row.siblings}`);

describe("audioFilesRows", () => {
  it("starts below the folder all is in, folders first, and opens only what was opened", () => {
    expect(names(FILES, [])).toEqual(["1 a 1/4", "1 c 2/4", "1 readme.txt 3/4", "1 +4 4/4"]);
    expect(names(FILES, ["work/a/b"])).toEqual(names(FILES, []));
    expect(names(FILES, ["work/a", "work/a/b"])).toEqual([
      "1 a 1/4", "2 b 1/2", "3 2.mp3 1/2", "3 +2 2/2", "2 1.mp3 2/2", "1 c 2/4", "1 readme.txt 3/4", "1 +4 4/4",
    ]);
  });

  it("lists the files of a folder in two versions under each, and what is spread first", () => {
    const opened = openedAround(MIXED, "work/a/1.wav");
    expect(names(MIXED, opened)).toEqual([
      "1 media.source.allTracks 1/3", "1 a 2/3", "2 MP3 1/2", "2 WAV 2/2", "3 1.wav 1/1", "1 b 3/3",
    ]);
    expect(audioInTreeOrder(MIXED)).toEqual(["work/a/1.mp3", "work/a/2.mp3", "work/a/1.wav", "work/b/3.mp3"]);
  });

  it("is only the numbered tracks of a work with one folder of audio", () => {
    const files = { ...FILES, files: [audio("work/a/1.mp3"), audio("work/a/2.mp3"), FILES.files[2]!] };
    expect(names(files, [])).toEqual(["1 1.mp3 1/2", "1 2.mp3 2/2"]);
    expect(audioFilesRows(files, []).map((row) => row.kind === "file" && row.number)).toEqual([1, 2]);
  });
});

it("opens the way to a track, and one folder more or less", () => {
  expect(openedAround(FILES, "work/a/b/2.mp3")).toEqual(["work/a", "work/a/b"]);
  expect(openedAround(FILES, null)).toEqual([]);
  expect(withFolder(["a"], { folder: "b", open: true })).toEqual(["a", "b"]);
  expect(withFolder(["a", "b"], { folder: "a", open: false })).toEqual(["b"]);
});

it("knows what each folder plays: its own audio, or what it was said to play", () => {
  const files = { ...FILES, folders: [folder("work", { plays: ["work/a/1.mp3"] }), folder("work/a"), folder("work/c", { tracks: 0 })] };
  expect([...playedByFolder(files)]).toEqual([["work", ["work/a/1.mp3"]], ["work/a", ["work/a/1.mp3"]], ["work/c", []]]);
});

it("names a version by what tells it apart", () => {
  const t = (key: string) => key.replace("media.source.", "~");
  expect(audioSetName(version("a", "wav", true, [], { plain: true, quality: "96khz", trial: true }), t))
    .toBe("WAV · ~plain · 96khz · ~trial");
  expect(audioSetName(version("a", "wav", false, []), t)).toBe("~allTracks · WAV");
});

describe("canPlayAudio", () => {
  const plays = (source: AudioSource, startAt: string | null = null, limited = false, files: AudioFiles | null = FILES) =>
    canPlayAudio({ files, list: [{ path: "x.mp3", missing: true }, { path: "y.mp3", missing: false }], limited }, source, startAt);
  const of = (path: string): AudioSource => ({ kind: "folder", of: path });

  it("takes a listed folder with audio, and only a file of its own to start at", () => {
    expect(plays(of("work/a"))).toBe(true);
    expect(plays(of("work/a"), "work/a/1.mp3")).toBe(true);
    expect(plays(of("work/a"), "work/a/b/2.mp3")).toBe(false);
    expect(plays(of("work"), "work/readme.txt")).toBe(false);
    expect(plays(of("work/c"))).toBe(false);
    expect(plays(of("elsewhere"))).toBe(false);
    expect(plays({ kind: "automatic" })).toBe(false);
    expect(plays(of("work/a"), null, false, null)).toBe(false);
  });

  it("takes a set and its tracks, picked tracks of the work, and what is there of the list", () => {
    const { source } = MIXED.sets[1]!;
    expect(plays(source, "work/a/1.wav", false, MIXED)).toBe(true);
    expect(plays(source, "work/a/1.mp3", false, MIXED)).toBe(false);
    expect(plays({ kind: "automatic" }, null, false, MIXED)).toBe(true);
    expect(plays({ kind: "picked", of: ["work/a/1.mp3"] })).toBe(true);
    expect(plays({ kind: "picked", of: ["work/a/1.mp3", "work/readme.txt"] })).toBe(false);
    expect(plays({ kind: "picked", of: [] })).toBe(false);
    expect(plays({ kind: "list" }, null, false, null)).toBe(true);
    expect(plays({ kind: "list" }, "y.mp3")).toBe(true);
    expect(plays({ kind: "list" }, "x.mp3")).toBe(false);
  });

  it("takes no folder with a track too large to load whole", () => {
    const with_ = (largestTrackBytes: number | null) =>
      ({ ...FILES, folders: [folder("work/a", { largestTrackBytes })] });
    expect(plays(of("work/a"), null, true, with_(LARGEST_LOADED_TRACK_BYTES))).toBe(true);
    expect(plays(of("work/a"), null, true, with_(LARGEST_LOADED_TRACK_BYTES + 1))).toBe(false);
    expect(plays(of("work/a"), null, true, with_(null))).toBe(false);
    expect(plays(of("work/a"), null, false, with_(null))).toBe(true);
  });
});
