// @vitest-environment jsdom

import { afterEach, describe, expect, it, vi } from "vitest";

import { readAccentColor } from "./miniPlayer";

describe("mini player accent", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
    document.documentElement.style.removeProperty("--color-accent");
  });

  function drawsAs(pixel: number[]) {
    const context = {
      fillStyle: "",
      fillRect: vi.fn(),
      getImageData: vi.fn(() => ({ data: Uint8ClampedArray.from(pixel) })),
    };
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(context as never);
    return context;
  }

  it("gives the accent the page draws as sRGB hex", () => {
    vi.stubGlobal("CSS", { supports: (property: string, value: string) => property === "color" && value.startsWith("oklch(") });
    document.documentElement.style.setProperty("--color-accent", "oklch(72% 0.2 350)");
    const context = drawsAs([255, 92, 138, 255]);

    expect(readAccentColor()).toBe("#ff5c8a");
    expect(context.fillStyle).toBe("oklch(72% 0.2 350)");
  });

  it("gives none for no accent, a value that is no colour, or a page that cannot draw", () => {
    vi.stubGlobal("CSS", { supports: (_property: string, value: string) => value.startsWith("oklch(") });
    drawsAs([255, 92, 138, 255]);
    expect(readAccentColor()).toBeNull();
    document.documentElement.style.setProperty("--color-accent", "not a colour");
    expect(readAccentColor()).toBeNull();
    document.documentElement.style.setProperty("--color-accent", "oklch(72% 0.2 350)");
    drawsAs([0, 0, 0, 0]);
    expect(readAccentColor()).toBeNull();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
    expect(readAccentColor()).toBeNull();
  });
});
