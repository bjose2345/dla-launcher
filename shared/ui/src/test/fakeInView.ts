import { vi } from "vitest";

export type FakeInView = ReturnType<typeof fakeInView>;

/** Frames and an IntersectionObserver that move only when told to; undone by `vi.unstubAllGlobals`. */
export function fakeInView() {
  let frames = new Map<number, FrameRequestCallback>();
  let lastFrame = 0;
  const watching = new Map<Element, { tell: IntersectionObserverCallback; options?: IntersectionObserverInit }>();

  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
    lastFrame += 1;
    frames.set(lastFrame, callback);
    return lastFrame;
  });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => void frames.delete(id));
  vi.stubGlobal("IntersectionObserver", class {
    readonly #targets = new Set<Element>();
    constructor(readonly tell: IntersectionObserverCallback, readonly options?: IntersectionObserverInit) {}
    observe(element: Element) {
      this.#targets.add(element);
      watching.set(element, { tell: this.tell, options: this.options });
    }
    disconnect() {
      for (const element of this.#targets) watching.delete(element);
    }
  });

  return {
    /** How many frames are asked for. */
    waiting: () => frames.size,
    frame: (time: number) => {
      const due = frames;
      frames = new Map();
      for (const callback of due.values()) callback(time);
    },
    show: (element: Element, isIntersecting: boolean) => {
      watching.get(element)?.tell([{ isIntersecting } as IntersectionObserverEntry], {} as IntersectionObserver);
    },
    watched: (element: Element) => watching.has(element),
    options: (element: Element) => watching.get(element)?.options,
  };
}
