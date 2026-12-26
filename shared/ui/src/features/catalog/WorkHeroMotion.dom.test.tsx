// @vitest-environment jsdom

import { cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import { fakeInView, type FakeInView } from "../../test/fakeInView";
import { useHeroBackdropParallax, WorkHeroAmbient } from "./WorkHeroAmbient";
import { WorkRatingPanel } from "./WorkRatingPanel";

let view: FakeInView;
const clears = vi.fn();

beforeEach(() => {
  view = fakeInView();
  clears.mockClear();
  const gradient = { addColorStop: () => undefined };
  const context = new Proxy({ clearRect: clears } as Record<string, unknown>, {
    get: (drawn, name) => drawn[String(name)] ?? (() => gradient),
    set: () => true,
  });
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(context as unknown as RenderingContext);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function reduceMotion() {
  vi.stubGlobal("matchMedia", (media: string) => ({ media, matches: media.includes("reduce") }));
}

function Hero() {
  return <section data-testid="hero" ref={useHeroBackdropParallax()}><WorkHeroAmbient theme="dark" /></section>;
}

// No score: the count-up asks for frames of its own.
const emblem = <PresentationProvider><WorkRatingPanel rating={null} /></PresentationProvider>;

describe.each([["the hero's stripes", <Hero />], ["the rating emblem", emblem]])("%s", (_name, element) => {
  it("is drawn every frame in view, rests out of view, and moves on when it is back", () => {
    const canvas = render(element).container.querySelector("canvas")!;
    view.frame(16);
    view.frame(32);
    expect(clears).toHaveBeenCalledTimes(2);

    view.show(canvas, false);
    view.frame(48);
    expect(clears).toHaveBeenCalledTimes(2);
    expect(view.waiting()).toBe(0);

    view.show(canvas, true);
    view.frame(64);
    view.frame(80);
    expect(clears).toHaveBeenCalledTimes(4);
  });

  it("is one still picture under reduced motion", () => {
    reduceMotion();
    render(element);

    expect(clears).toHaveBeenCalledOnce();
    expect(view.waiting()).toBe(0);
  });
});

it("the hero says when it is out of view, which holds its backdrop", () => {
  const { container } = render(<Hero />);
  const hero = container.querySelector("section")!;
  expect(hero.hasAttribute("data-out-of-view")).toBe(false);

  view.show(hero, false);
  expect(hero.hasAttribute("data-out-of-view")).toBe(true);

  view.show(hero, true);
  expect(hero.hasAttribute("data-out-of-view")).toBe(false);
});
