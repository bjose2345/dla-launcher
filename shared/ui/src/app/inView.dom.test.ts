// @vitest-environment jsdom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { fakeInView, type FakeInView } from "../test/fakeInView";
import { animateInView, watchInView } from "./inView";

let view: FakeInView;
let stops: Array<() => void> = [];

beforeEach(() => {
  view = fakeInView();
});

afterEach(() => {
  for (const stop of stops) stop();
  stops = [];
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  document.body.replaceChildren();
});

function canvasInScroller() {
  const scroller = document.createElement("main");
  scroller.style.overflowY = "auto";
  const canvas = document.createElement("canvas");
  scroller.append(document.createElement("section"));
  scroller.firstElementChild!.append(canvas);
  document.body.append(scroller);
  return { canvas, scroller };
}

describe("animateInView", () => {
  it("draws every frame in view, rests out of view, and goes on with the clock's time", () => {
    const { canvas } = canvasInScroller();
    const draw = vi.fn();
    stops.push(animateInView(canvas, draw));

    view.frame(16);
    view.frame(32);
    expect(draw.mock.calls).toEqual([[16], [32]]);

    view.show(canvas, false);
    expect(view.waiting()).toBe(0);
    view.frame(48);
    expect(draw).toHaveBeenCalledTimes(2);

    view.show(canvas, true);
    view.show(canvas, true);
    expect(view.waiting()).toBe(1);
    view.frame(9_000);
    expect(draw).toHaveBeenLastCalledWith(9_000);
  });

  it("rests while the window is hidden, in view or not", () => {
    const { canvas } = canvasInScroller();
    stops.push(animateInView(canvas, vi.fn()));
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
    document.dispatchEvent(new Event("visibilitychange"));
    expect(view.waiting()).toBe(0);

    view.show(canvas, false);
    hidden.mockReturnValue(false);
    document.dispatchEvent(new Event("visibilitychange"));
    expect(view.waiting()).toBe(0);

    view.show(canvas, true);
    expect(view.waiting()).toBe(1);
  });

  it("leaves nothing behind", () => {
    const { canvas } = canvasInScroller();
    const stop = animateInView(canvas, vi.fn());
    view.frame(16);

    stop();

    expect(view.waiting()).toBe(0);
    expect(view.watched(canvas)).toBe(false);
    document.dispatchEvent(new Event("visibilitychange"));
    expect(view.waiting()).toBe(0);
  });
});

it("watches from the element that scrolls, with room to move before the edge", () => {
  const { canvas, scroller } = canvasInScroller();
  watchInView(canvas, vi.fn());

  expect(view.options(canvas)).toEqual({ root: scroller, rootMargin: "120px" });
});
