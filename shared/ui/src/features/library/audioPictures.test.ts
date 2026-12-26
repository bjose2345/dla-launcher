import { describe, expect, it } from "vitest";

import {
  knownPicture,
  pictureChoices,
  readAudioPanelHidden,
  readAudioPictures,
  stageFit,
  stepPicture,
  writeAudioPanelHidden,
  writeAudioPictures,
  type PictureSize,
} from "./audioPictures";

function createMemoryStorage() {
  const values = new Map<string, string>();
  return {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value);
    },
    values,
  };
}

describe("audio pictures", () => {
  it("shows the panel until it is hidden, and keeps that for every work", () => {
    const storage = createMemoryStorage();
    expect(readAudioPanelHidden(storage)).toBe(false);

    writeAudioPanelHidden(true, storage);
    expect(readAudioPanelHidden(storage)).toBe(true);
    expect([...storage.values.keys()]).toEqual(["dla.library.audio-panel"]);

    writeAudioPanelHidden(false, storage);
    expect(readAudioPanelHidden(storage)).toBe(false);
  });

  it("keeps the picture, the slideshow and Move slowly per work, the cover and off by default", () => {
    const storage = createMemoryStorage();
    const defaults = { picture: null, slideshow: false, drift: false };
    expect(readAudioPictures("installation-1", storage)).toEqual(defaults);

    writeAudioPictures("installation-1", { picture: "cg/b.png", slideshow: true, drift: true }, storage);

    expect(readAudioPictures("installation-1", storage)).toEqual({ picture: "cg/b.png", slideshow: true, drift: true });
    expect(readAudioPictures("installation-2", storage)).toEqual(defaults);
  });

  it("reads a damaged entry, or one kept before Move slowly, as the defaults", () => {
    const storage = createMemoryStorage();
    const defaults = { picture: null, slideshow: false, drift: false };
    storage.setItem("dla-launcher:audio-picture:v1:installation-1", "{\"picture\":7,\"slideshow\":\"yes\",\"drift\":1}");
    expect(readAudioPictures("installation-1", storage)).toEqual(defaults);

    storage.setItem("dla-launcher:audio-picture:v1:installation-1", "not json");
    expect(readAudioPictures("installation-1", storage)).toEqual(defaults);

    storage.setItem("dla-launcher:audio-picture:v1:installation-1", "{\"picture\":\"cg/a.png\",\"slideshow\":true}");
    expect(readAudioPictures("installation-1", storage)).toEqual({ picture: "cg/a.png", slideshow: true, drift: false });
  });

  it("falls back to the cover for a picture the work no longer has", () => {
    expect(knownPicture("cg/b.png", ["cg/a.png", "cg/b.png"])).toBe("cg/b.png");
    expect(knownPicture("cg/gone.png", ["cg/a.png"])).toBeNull();
    expect(knownPicture(null, ["cg/a.png"])).toBeNull();
  });

  it("steps from the cover through the pictures and round again", () => {
    const choices = pictureChoices(["cg/a.png", "cg/b.png"]);
    expect(choices).toEqual([null, "cg/a.png", "cg/b.png"]);

    expect(stepPicture(choices, null, 1)).toBe("cg/a.png");
    expect(stepPicture(choices, "cg/b.png", 1)).toBeNull();
    expect(stepPicture(choices, null, -1)).toBe("cg/b.png");
    expect(stepPicture(choices, "cg/missing.png", 1)).toBe("cg/a.png");
    expect(stepPicture([], null, 1)).toBeNull();
  });
});

const size = (width: number, height: number): PictureSize => ({ width, height });

// A window of about 1600 by 900 pixels and one of 900 by 800 (the drawer at
// the bottom): the stage beside the drawer and the whole stage.
const BOXES = {
  wideShown: size(1206, 720),
  wideHidden: size(1564, 720),
  narrowShown: size(864, 298),
  narrowHidden: size(864, 620),
};
const SHAPES = {
  "4:3 cover": size(560, 420),
  "16:9": size(1920, 1080),
  "2:3": size(1200, 1800),
  "9:16": size(1080, 1920),
};

function fits(moving: boolean) {
  return Object.fromEntries(Object.entries(SHAPES).map(([shape, picture]) => [
    shape,
    Object.fromEntries(Object.entries(BOXES).map(([box, stage]) => {
      const fit = stageFit(picture, stage, moving);
      return [box, fit.kind === "drift" ? `drift-${fit.axis} ${fit.seconds}s` : fit.kind];
    })),
  ]));
}

describe("audio stage fit", () => {
  it("fills a box close to the picture's shape and shows the picture whole once filling would cut over a quarter", () => {
    expect(fits(false)).toEqual({
      "4:3 cover": { wideShown: "fill", wideHidden: "whole", narrowShown: "whole", narrowHidden: "fill" },
      "16:9": { wideShown: "fill", wideHidden: "fill", narrowShown: "whole", narrowHidden: "fill" },
      "2:3": { wideShown: "whole", wideHidden: "whole", narrowShown: "whole", narrowHidden: "whole" },
      "9:16": { wideShown: "whole", wideHidden: "whole", narrowShown: "whole", narrowHidden: "whole" },
    });
  });

  it("fills up to exactly a quarter cut, on either side", () => {
    expect(stageFit(size(300, 400), size(400, 400), false).kind).toBe("fill");
    expect(stageFit(size(299, 400), size(400, 400), false).kind).toBe("whole");
    expect(stageFit(size(400, 300), size(400, 400), false).kind).toBe("fill");
    expect(stageFit(size(400, 299), size(400, 400), false).kind).toBe("whole");
  });

  it("moves a picture along its cut side at one pace on screen, and zooms one with little to drift over", () => {
    expect(fits(true)).toEqual({
      "4:3 cover": { wideShown: "zoom", wideHidden: "drift-y 20s", narrowShown: "drift-y 35.2s", narrowHidden: "zoom" },
      "16:9": { wideShown: "zoom", wideHidden: "zoom", narrowShown: "drift-y 20s", narrowHidden: "zoom" },
      "2:3": {
        wideShown: "drift-y 45.4s",
        wideHidden: "drift-y 67.8s",
        narrowShown: "drift-y 100.5s",
        narrowHidden: "drift-y 32.7s",
      },
      "9:16": {
        wideShown: "drift-y 59.3s",
        wideHidden: "drift-y 85.9s",
        narrowShown: "drift-y 124.6s",
        narrowHidden: "drift-y 44.3s",
      },
    });
    expect(stageFit(size(3000, 1000), size(1000, 1000), true)).toEqual({ kind: "drift", axis: "x", seconds: 60 });
  });

  it("fills, or zooms when moving, while the picture's or the box's size is not known", () => {
    expect(stageFit(null, BOXES.wideShown, false)).toEqual({ kind: "fill" });
    expect(stageFit(SHAPES["2:3"], size(0, 0), false)).toEqual({ kind: "fill" });
    expect(stageFit(size(0, 0), BOXES.wideShown, true)).toEqual({ kind: "zoom" });
  });
});
