// @vitest-environment jsdom

import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { SubtitleCue } from "./types";
import { useShowingCues } from "./useAudioSubtitles";

const FIRST: SubtitleCue[] = [
  { startMs: 1_000, endMs: 2_000, text: "First" },
  { startMs: 2_000, endMs: 4_000, text: "Second" },
  { startMs: 6_000, endMs: 8_000, text: "Third" },
];
const NEXT_TRACK: SubtitleCue[] = [{ startMs: 0, endMs: 3_000, text: "Next track" }];

let frames = new Map<number, FrameRequestCallback>();
let lastFrame = 0;
let clock = 0;

function runFrame() {
  const pending = [...frames.values()];
  frames = new Map();
  act(() => {
    for (const callback of pending) callback(performance.now());
  });
}

function renderShowing(initial: { lists: SubtitleCue[][]; playing: boolean; position: number }) {
  let renders = 0;
  const view = renderHook(
    (props: { lists: SubtitleCue[][]; playing: boolean; position: number }) => {
      renders += 1;
      return useShowingCues(props.lists, () => clock, props.playing, props.position);
    },
    { initialProps: initial },
  );
  return { ...view, renders: () => renders };
}

beforeEach(() => {
  clock = 0;
  frames = new Map();
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
    lastFrame += 1;
    frames.set(lastFrame, callback);
    return lastFrame;
  });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => frames.delete(id));
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("following the cues", () => {
  it("reads the element every frame while playing and renders only when the line changes", () => {
    const view = renderShowing({ lists: [FIRST], playing: true, position: 0 });
    expect(view.result.current).toEqual([-1]);
    const settled = view.renders();

    for (const at of [0.2, 0.5, 0.9]) {
      clock = at;
      runFrame();
    }
    expect(view.result.current).toEqual([-1]);
    expect(view.renders()).toBe(settled);

    clock = 1.0;
    runFrame();
    expect(view.result.current).toEqual([0]);
    clock = 1.5;
    runFrame();
    clock = 2.0;
    runFrame();
    expect(view.result.current).toEqual([1]);
    expect(view.renders()).toBe(settled + 2);
  });

  it("needs nothing for a faster speed: the element's own time is read", () => {
    const view = renderShowing({ lists: [FIRST], playing: true, position: 0 });

    for (const at of [1.2, 3.6, 6.0]) {
      clock = at;
      runFrame();
    }

    expect(view.result.current).toEqual([2]);
  });

  it("stops reading frames when paused, and finds the line once after a seek", () => {
    const view = renderShowing({ lists: [FIRST], playing: true, position: 0 });
    view.rerender({ lists: [FIRST], playing: false, position: 0 });
    expect(frames.size).toBe(0);

    clock = 6.5;
    view.rerender({ lists: [FIRST], playing: false, position: 6.5 });

    expect(view.result.current).toEqual([2]);
    expect(frames.size).toBe(0);
  });

  it("starts again from the new track's cues when the track changes", () => {
    clock = 1.5;
    const view = renderShowing({ lists: [FIRST], playing: true, position: 1.5 });
    expect(view.result.current).toEqual([0]);

    clock = 0.2;
    view.rerender({ lists: [NEXT_TRACK], playing: true, position: 0 });

    expect(view.result.current).toEqual([0]);
    view.rerender({ lists: [[]], playing: true, position: 0 });
    expect(view.result.current).toEqual([-1]);
    expect(frames.size).toBe(0);
  });

  it("follows two lists at once and reads no frames while the page is hidden", () => {
    const visibility = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
    clock = 2.5;
    const view = renderShowing({ lists: [FIRST, NEXT_TRACK], playing: true, position: 2.5 });

    expect(view.result.current).toEqual([1, 0]);
    expect(frames.size).toBe(0);

    visibility.mockReturnValue("visible");
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(frames.size).toBe(1);
    clock = 3.5;
    runFrame();
    expect(view.result.current).toEqual([1, -1]);
  });
});
