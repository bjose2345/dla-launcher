import { describe, expect, it } from "vitest";

import { COVER_PATTERN_COLUMNS, COVER_PATTERN_ROWS, coverPattern, coverPatternPath } from "./coverPattern";

describe("coverPattern", () => {
  it("gives a work the same picture every time, and another work another one", () => {
    const first = coverPattern("Moonlit garden");

    expect(first).toHaveLength(COVER_PATTERN_COLUMNS * COVER_PATTERN_ROWS);
    expect(coverPattern("Moonlit garden")).toEqual(first);
    expect(coverPattern("Harbor at dusk")).not.toEqual(first);
    expect(coverPattern("月の庭")).not.toEqual(coverPattern("月の港"));
  });

  it("fills most cells, in both tones, at a strength that shows", () => {
    const cells = coverPattern("Paper lanterns");
    const filled = cells.filter((cell) => cell.strength > 0);

    expect(filled.length).toBeGreaterThan(cells.length / 2);
    expect(filled.length).toBeLessThan(cells.length);
    expect(new Set(filled.map((cell) => cell.tone))).toEqual(new Set(["a", "b"]));
    expect(filled.every((cell) => cell.strength >= 0.35 && cell.strength <= 0.9)).toBe(true);
  });

  it("draws a quarter disc from the cell's corner along its two sides", () => {
    const cell = { column: 2, row: 1, tone: "a" as const, strength: 0.5 };

    expect(coverPatternPath({ ...cell, corner: 0 })).toBe("M2 1h1a1 1 0 0 1 -1 1z");
    expect(coverPatternPath({ ...cell, corner: 1 })).toBe("M3 1h-1a1 1 0 0 0 1 1z");
    expect(coverPatternPath({ ...cell, corner: 2 })).toBe("M3 2h-1a1 1 0 0 1 1 -1z");
    expect(coverPatternPath({ ...cell, corner: 3 })).toBe("M2 2h1a1 1 0 0 0 -1 -1z");
  });
});
