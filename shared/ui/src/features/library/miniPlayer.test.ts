import { describe, expect, it } from "vitest";

import { subtitleView } from "./audioSubtitles";
import {
  miniPlayerCovers,
  miniPlayerLine,
  readMiniPlayerEvent,
  readMiniPlayerSetting,
  writeMiniPlayerSetting,
} from "./miniPlayer";
import type { SubtitleTrack } from "./types";

const JAPANESE: SubtitleTrack = {
  id: "ja",
  origin: "pack",
  language: "ja",
  label: "ja",
  cues: [{ startMs: 0, endMs: 2_000, text: "おはよう", romaji: "ohayou" }],
};
const ENGLISH: SubtitleTrack = {
  id: "en",
  origin: "pack",
  language: "en",
  label: "en",
  cues: [{ startMs: 0, endMs: 2_000, text: "Good morning" }],
};
const TRACKS = [JAPANESE, ENGLISH];

function line(choice: string | null, script: "kanji" | "romaji" | "kanjiRomaji") {
  const view = subtitleView({ choice, other: null, script }, TRACKS);
  return miniPlayerLine(view, script, view.main?.cues[0], view.japanese?.cues[0]);
}

describe("mini player line", () => {
  it("follows the subtitle choice and how Japanese is written", () => {
    expect(line("off", "kanji")).toEqual({});
    expect(line("en", "romaji")).toEqual({ english: "Good morning" });
    expect(line("ja", "kanji")).toEqual({ japanese: "おはよう" });
    expect(line("ja", "romaji")).toEqual({ romaji: "ohayou" });
    expect(line("ja", "kanjiRomaji")).toEqual({ japanese: "おはよう", romaji: "ohayou" });
    expect(line("both", "kanjiRomaji")).toEqual({ japanese: "おはよう", romaji: "ohayou", english: "Good morning" });
    expect(line("both", "romaji")).toEqual({ romaji: "ohayou", english: "Good morning" });
  });

  it("shows nothing between cues", () => {
    const view = subtitleView({ choice: "both", other: null, script: "kanji" }, TRACKS);
    expect(miniPlayerLine(view, "kanji", undefined, undefined)).toEqual({});
  });
});

describe("mini player events", () => {
  it("takes only the events it knows, with sound values", () => {
    expect(readMiniPlayerEvent({ kind: "command", name: "next" })).toEqual({ kind: "command", name: "next" });
    expect(readMiniPlayerEvent({ kind: "command", name: "dance" })).toBeNull();
    expect(readMiniPlayerEvent({ kind: "seek", position: 12.5 })).toEqual({ kind: "seek", position: 12.5 });
    expect(readMiniPlayerEvent({ kind: "seek", position: -1 })).toBeNull();
    expect(readMiniPlayerEvent({ kind: "seek", position: Number.NaN })).toBeNull();
    expect(readMiniPlayerEvent({ kind: "minimized", minimized: true })).toEqual({ kind: "minimized", minimized: true });
    expect(readMiniPlayerEvent({ kind: "minimized" })).toBeNull();
    expect(readMiniPlayerEvent({ kind: "ended" })).toEqual({ kind: "ended" });
    expect(readMiniPlayerEvent({ kind: "unavailable" })).toEqual({ kind: "unavailable" });
    expect(readMiniPlayerEvent({ kind: "restart" })).toBeNull();
    expect(readMiniPlayerEvent("command")).toBeNull();
    expect(readMiniPlayerEvent(null)).toBeNull();
  });
});

describe("mini player covers", () => {
  it("lists every thumbnail in the catalog's order, then the main pictures, as the page has them, then the user's cover", () => {
    // The app's gateway gives the page each catalog picture through its cover protocol.
    const page = (source: string) => `http://dla-cover.localhost/${encodeURIComponent(source)}`;
    const artwork = {
      code: "RJ00000101",
      mainImageUrls: [page("https://img.dlsite.jp/main.jpg"), page("https://img.dlsite.jp/small-2.jpg")],
      thumbnailUrls: [
        page("https://img.dlsitearchive.com/small-1.jpg"),
        page("https://img.dlsitearchive.com/small-2.jpg"),
        page("https://img.dlsitearchive.com/small-1.jpg"),
        page("https://img.dlsite.jp/small-1.jpg"),
        page("https://img.dlsite.jp/small-2.jpg"),
      ],
    };
    expect(miniPlayerCovers("installation-1", {
      title: "A",
      artwork,
      cover: "dla-media://localhost/artwork/installation-1/artwork-1",
      coverArtwork: "artwork-1",
    })).toEqual([
      { kind: "thumbnail", url: page("https://img.dlsitearchive.com/small-1.jpg") },
      { kind: "thumbnail", url: page("https://img.dlsitearchive.com/small-2.jpg") },
      { kind: "thumbnail", url: page("https://img.dlsite.jp/small-1.jpg") },
      { kind: "thumbnail", url: page("https://img.dlsite.jp/small-2.jpg") },
      { kind: "catalog", url: page("https://img.dlsite.jp/main.jpg") },
      { kind: "own", installationId: "installation-1", artworkId: "artwork-1" },
    ]);
    expect(miniPlayerCovers("installation-1", {
      title: "A",
      artwork: { code: "RJ00000101", mainImageUrls: [page("https://img.dlsite.jp/main.jpg")], thumbnailUrls: [] },
      cover: null,
      coverArtwork: null,
    })).toEqual([{ kind: "catalog", url: page("https://img.dlsite.jp/main.jpg") }]);
    expect(miniPlayerCovers("installation-1", { title: "A", artwork: null, cover: null, coverArtwork: null })).toEqual([]);
    expect(miniPlayerCovers("installation-1", null)).toEqual([]);
  });
});

describe("mini player setting", () => {
  it("is off until switched on, and stays as set", () => {
    const values = new Map<string, string>();
    const storage = {
      getItem: (key: string) => values.get(key) ?? null,
      setItem: (key: string, value: string) => void values.set(key, value),
    };
    expect(readMiniPlayerSetting(storage)).toEqual({ whenMinimized: false });
    writeMiniPlayerSetting({ whenMinimized: true }, storage);
    expect(readMiniPlayerSetting(storage)).toEqual({ whenMinimized: true });
    values.set("dla.library.audio-mini-player", "{\"whenMinimized\":\"yes\"}");
    expect(readMiniPlayerSetting(storage)).toEqual({ whenMinimized: false });
  });
});
