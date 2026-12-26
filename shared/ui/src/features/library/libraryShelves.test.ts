import { describe, expect, it } from "vitest";

import { resumePercent } from "./libraryHome";
import type { MediaResume } from "./types";

describe("library shelf presentation", () => {
  it("bounds determinate media progress and leaves readers indeterminate", () => {
    expect(resumePercent(resume(25_000, 100_000))).toBe(25);
    expect(resumePercent(resume(120_000, 100_000))).toBe(100);
    expect(resumePercent(resume(-1, 100_000))).toBe(0);
    expect(resumePercent(resume(1, null))).toBeNull();
  });
});

function resume(positionMs: number, durationMs: number | null): MediaResume {
  return {
    installationId: "installation",
    action: "play_audio",
    relativePath: "track.flac",
    positionMs,
    durationMs,
    completed: false,
    updatedAt: "2026-08-09T10:00:00Z",
  };
}
