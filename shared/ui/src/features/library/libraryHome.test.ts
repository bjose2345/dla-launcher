import { describe, expect, it } from "vitest";

import {
  featuredInstallationId,
  libraryContentKind,
  libraryDisplayCode,
  libraryDisplayCreator,
  libraryReleaseDate,
  resumePlaceLabel,
  lastOpenedByInstallation,
  lastPlayedDay,
  launchTotalsByInstallation,
  libraryLensCounts,
  matchesLibraryLens,
  playTimeParts,
  featureTitleSize,
} from "./libraryHome";
import type { CatalogWork } from "../catalog";
import type { Installation, LibraryShelves, OwnWorkDetails } from "./types";

describe("works outside the catalog", () => {
  const own: OwnWorkDetails = {
    installationId: "installation-1",
    circle: "My circle",
    code: "D_123456",
    releaseDate: "2023-03-12",
    kind: "images",
    tags: [],
    description: null,
    cover: null,
    samples: [],
    updatedAt: "2026-10-28T00:00:00Z",
  };

  it("shows the user's circle, code and date, and never a folder", () => {
    const value = installation();
    value.detection.catalogIdentity = null;
    expect(libraryDisplayCreator(undefined, true, own)).toBe("My circle");
    expect(libraryDisplayCreator(undefined, true)).toBe("");
    expect(libraryDisplayCode(value, own)).toBe("D_123456");
    expect(libraryDisplayCode(value)).toBeNull();
    expect(libraryReleaseDate(undefined, own)).toBe("2023-03-12");
  });

  it("keeps the catalog's details over the user's once a work is matched", () => {
    const work = { code: "RJ01000001", circles: [], releaseDate: "2024-01-01" } as unknown as CatalogWork;
    expect(libraryDisplayCreator(work, true, own)).toBe("");
    expect(libraryReleaseDate(work, own)).toBe("2024-01-01");
  });

  it("says where a reading stands without the folders of the file", () => {
    const t = (key: string, values?: Record<string, string | number>) => `${key}:${JSON.stringify(values ?? {})}`;
    expect(resumePlaceLabel("read_images", "Set/main/027.jpg", 27, 425, t)).toBe('viewer.imageOf:{"image":27,"total":425}');
    expect(resumePlaceLabel("open_document", "Book/book.pdf", 7, 26, t)).toBe('reader.pageOf:{"page":7,"total":26}');
    expect(resumePlaceLabel("play_audio", "Album/disc 1/03 Track.mp3", 0, null, t)).toBe("03 Track");
  });
});

describe("library home presentation", () => {
  it("derives the content surface from the reviewed action", () => {
    const value = installation();
    expect(libraryContentKind(value, "play_audio")).toBe("audio");
    expect(libraryContentKind(value, "read_images")).toBe("images");
    expect(libraryContentKind(value, "play_video")).toBe("video");
    expect(libraryContentKind(value, "open_document")).toBe("documents");
    expect(libraryContentKind(value, "launch_executable")).toBe("apps");
  });

  it("falls back to detected content without inventing an action", () => {
    const value = installation();
    value.detection.contentItems = [
      { relativePath: "01.mp3", pathKey: "01.mp3", mediaType: "audio", sizeBytes: null, modifiedAt: null, confidence: "high", reasonCodes: [] },
      { relativePath: "02.mp3", pathKey: "02.mp3", mediaType: "audio", sizeBytes: null, modifiedAt: null, confidence: "high", reasonCodes: [] },
      { relativePath: "cover.jpg", pathKey: "cover.jpg", mediaType: "image", sizeBytes: null, modifiedAt: null, confidence: "high", reasonCodes: [] },
    ];
    expect(libraryContentKind(value, null)).toBe("audio");
  });

  it("features a newer resume ahead of older launch activity", () => {
    const shelves = {
      installations: [{ ...installation(), id: "fallback" }],
      recent: [{ installationId: "recent", action: "play_audio", kind: "media_session", occurredAt: "2026-08-13T10:00:00Z", active: false }],
      continueItems: [{ installationId: "resume", action: "play_audio", relativePath: "01.mp3", positionMs: 1, durationMs: 2, completed: false, updatedAt: "2026-08-13T11:00:00Z" }],
      neverLaunched: ["new"],
      unfinished: [],
      launchTotals: [],
    } satisfies LibraryShelves;
    expect(featuredInstallationId(shelves)).toBe("resume");
  });

  it("features a newer launch ahead of older unfinished activity", () => {
    const shelves = {
      installations: [{ ...installation(), id: "fallback" }],
      recent: [{ installationId: "recent", action: "launch_executable", kind: "executable_launch", occurredAt: "2026-08-13T11:00:00Z", active: false }],
      continueItems: [{ installationId: "resume", action: "open_document", relativePath: "book.pdf", positionMs: 1, durationMs: 2, completed: false, updatedAt: "2026-08-13T10:00:00Z" }],
      neverLaunched: ["new"],
      unfinished: [],
      launchTotals: [],
    } satisfies LibraryShelves;
    expect(featuredInstallationId(shelves)).toBe("recent");
  });

  it("features the most relevant activity inside the active lens", () => {
    const shelves = {
      installations: [
        { ...installation(), id: "video" },
        { ...installation(), id: "audio" },
      ],
      recent: [
        { installationId: "video", action: "play_video", kind: "media_session", occurredAt: "2026-08-13T11:00:00Z", active: false },
        { installationId: "audio", action: "play_audio", kind: "media_session", occurredAt: "2026-08-13T10:00:00Z", active: false },
      ],
      continueItems: [
        { installationId: "video", action: "play_video", relativePath: "movie.mp4", positionMs: 1, durationMs: 2, completed: false, updatedAt: "2026-08-13T11:00:00Z" },
      ],
      neverLaunched: [],
      unfinished: [],
      launchTotals: [],
    } satisfies LibraryShelves;

    expect(featuredInstallationId(shelves, new Set(["audio"]))).toBe("audio");
  });
});

function installation(): Installation {
  return {
    id: "installation",
    scanRootId: null,
    rootPath: "/library/RJ00000001",
    platform: "linux",
    status: "ready",
    detection: {
      sourceScanSessionId: null,
      catalogIdentity: null,
      suggestedStatus: "ready",
      contentItems: [],
      launchCandidates: [],
      packageInspection: null,
    },
    overrides: {
      catalogIdentity: null,
      customTitle: null,
      preferredAction: null,
      contentItems: [],
      reviewedAt: "2026-08-13T10:00:00Z",
    },
    discoveredAt: "2026-08-13T10:00:00Z",
    updatedAt: "2026-08-13T10:00:00Z",
  };
}

describe("libraryLensCounts", () => {
  it("counts every kind, so that all is the sum of the others", () => {
    const counts = libraryLensCounts(["audio", "audio", "apps", "other"]);
    expect(Object.fromEntries(counts)).toEqual({ all: 4, audio: 2, apps: 1, other: 1 });
  });

  it("reports an empty library", () => {
    expect(libraryLensCounts([]).get("all")).toBe(0);
  });
});

describe("matchesLibraryLens", () => {
  it("keeps everything under the all lens", () => {
    expect(matchesLibraryLens("all", "other")).toBe(true);
    expect(matchesLibraryLens("all", "audio")).toBe(true);
  });

  it("hides unclassified works behind a specific lens", () => {
    expect(matchesLibraryLens("audio", "audio")).toBe(true);
    expect(matchesLibraryLens("audio", "other")).toBe(false);
    expect(matchesLibraryLens("apps", "audio")).toBe(false);
  });
});

describe("playTimeParts", () => {
  it("splits durations into whole hours and minutes", () => {
    expect(playTimeParts(0)).toEqual({ hours: 0, minutes: 0 });
    expect(playTimeParts(90_000)).toEqual({ hours: 0, minutes: 1 });
    expect(playTimeParts(67_320_000)).toEqual({ hours: 18, minutes: 42 });
  });

  it("never reports negative time", () => {
    expect(playTimeParts(-5_000)).toEqual({ hours: 0, minutes: 0 });
  });
});

describe("launchTotalsByInstallation", () => {
  it("indexes totals by installation", () => {
    const totals = launchTotalsByInstallation([
      { installationId: "game", launchCount: 4, totalDurationMs: 900_000, lastStartedAt: "2026-08-08T12:00:00Z" },
    ]);
    expect(totals.get("game")?.launchCount).toBe(4);
    expect(totals.get("absent")).toBeUndefined();
  });
});

describe("lastOpenedByInstallation", () => {
  it("knows the works that the shelves have no room for", () => {
    const last = lastOpenedByInstallation({
      recent: [], continueItems: [], unfinished: [], launchTotals: [],
      lastOpened: [{ installationId: "long-ago", openedAt: "2026-02-01T12:00:00Z" }],
    });
    expect([...last]).toEqual([["long-ago", "2026-02-01T12:00:00Z"]]);
  });

  it("takes the newest of starts, playback and reading, and leaves out a work with none", () => {
    const resume = {
      installationId: "both", action: "read_images" as const, relativePath: "1.png",
      positionMs: 1, durationMs: 2, completed: false, updatedAt: "2026-08-12T12:00:00Z",
    };
    const last = lastOpenedByInstallation({
      recent: [{
        installationId: "listened", action: "play_audio", kind: "media_session",
        occurredAt: "2026-08-11T12:00:00Z", active: false,
      }],
      continueItems: [],
      unfinished: [resume, { ...resume, installationId: "damaged", updatedAt: "" }],
      launchTotals: [
        { installationId: "both", launchCount: 1, totalDurationMs: 1, lastStartedAt: "2026-08-10T12:00:00Z" },
        { installationId: "played", launchCount: 1, totalDurationMs: 1, lastStartedAt: "2026-08-09T12:00:00Z" },
      ],
    });
    expect([...last]).toEqual([
      ["listened", "2026-08-11T12:00:00Z"],
      ["both", "2026-08-12T12:00:00Z"],
      ["played", "2026-08-09T12:00:00Z"],
    ]);
  });
});

describe("lastPlayedDay", () => {
  const now = new Date(2026, 10, 15, 0, 30);

  it("goes by the calendar day here, not by hours passed", () => {
    expect(lastPlayedDay(new Date(2026, 10, 15, 0, 5).toISOString(), now)).toBe("today");
    expect(lastPlayedDay(new Date(2026, 10, 14, 23, 55).toISOString(), now)).toBe("yesterday");
    expect(lastPlayedDay(new Date(2026, 10, 13, 23, 55).toISOString(), now)).toBeNull();
  });
});

describe("featureTitleSize", () => {
  it("sets a longer title smaller", () => {
    expect(featureTitleSize("Moonlit garden")).toBe("shortest");
    expect(featureTitleSize("The moonlit garden")).toBe("short");
    expect(featureTitleSize("The lighthouse keeper and the winter sea")).toBe("medium");
    expect(featureTitleSize("A".repeat(110))).toBe("long");
    expect(featureTitleSize("A".repeat(111))).toBe("longest");
  });

  it("counts a full-width character as two letters", () => {
    expect(featureTitleSize("月".repeat(7))).toBe("shortest");
    expect(featureTitleSize("月".repeat(14))).toBe("short");
    expect(featureTitleSize("月".repeat(15))).toBe("medium");
    expect(featureTitleSize("【" + "月".repeat(54) + "】")).toBe("longest");
  });
});
