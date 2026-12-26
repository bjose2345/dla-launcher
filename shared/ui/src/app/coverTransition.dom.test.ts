// @vitest-environment jsdom

import { waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { markCoverSource, withCoverTransition } from "./coverTransition";

// The browser's own method, as far as the transition uses it.
const browser = document as unknown as {
  startViewTransition?: (update: () => void | Promise<void>) => { finished: Promise<void> };
};

function picture(): HTMLElement {
  const element = document.createElement("span");
  document.body.appendChild(element);
  return element;
}

afterEach(() => {
  delete browser.startViewTransition;
  delete document.documentElement.dataset.coverTransition;
  document.body.replaceChildren();
  vi.useRealTimers();
});

describe("cover transition", () => {
  it("just navigates where the browser has no view transitions, and leaves no name behind", () => {
    const source = picture();
    const navigate = vi.fn();

    markCoverSource(source);
    expect(source.style.getPropertyValue("view-transition-name")).toBe("work-cover");
    withCoverTransition(navigate);

    expect(navigate).toHaveBeenCalledOnce();
    expect(source.style.getPropertyValue("view-transition-name")).toBe("");
    expect(document.documentElement.dataset.coverTransition).toBeUndefined();
  });

  it("takes the name off a picture no navigation picked up", () => {
    vi.useFakeTimers();
    const source = picture();

    markCoverSource(source);
    vi.runAllTimers();

    expect(source.style.getPropertyValue("view-transition-name")).toBe("");
    const navigate = vi.fn();
    withCoverTransition(navigate);
    expect(navigate).toHaveBeenCalledOnce();
  });

  it("navigates inside a view transition and hands the name over to the new page's cover", async () => {
    const source = picture();
    let update: (() => void | Promise<void>) | undefined;
    let finish: (() => void) | undefined;
    browser.startViewTransition = (callback) => {
      update = callback;
      return { finished: new Promise<void>((resolve) => { finish = resolve; }) };
    };
    const navigate = vi.fn(() => {
      const cover = document.createElement("div");
      cover.setAttribute("data-cover-target", "");
      document.body.appendChild(cover);
    });

    markCoverSource(source);
    withCoverTransition(navigate);

    // The old page is captured with the name still on the card's picture.
    expect(navigate).not.toHaveBeenCalled();
    expect(source.style.getPropertyValue("view-transition-name")).toBe("work-cover");
    expect(document.documentElement.dataset.coverTransition).toBe("");

    await update!();
    expect(navigate).toHaveBeenCalledOnce();
    expect(source.style.getPropertyValue("view-transition-name")).toBe("");

    finish!();
    await waitFor(() => expect(document.documentElement.dataset.coverTransition).toBeUndefined());
  });

  it("keeps the flag while a later transition is still under way", async () => {
    const finishes: (() => void)[] = [];
    browser.startViewTransition = () => ({
      finished: new Promise<void>((resolve) => { finishes.push(resolve); }),
    });

    markCoverSource(picture());
    withCoverTransition(vi.fn());
    markCoverSource(picture());
    withCoverTransition(vi.fn());
    expect(finishes).toHaveLength(2);

    finishes[0]!();
    await new Promise((resolve) => window.setTimeout(resolve, 0));
    expect(document.documentElement.dataset.coverTransition).toBe("");

    finishes[1]!();
    await waitFor(() => expect(document.documentElement.dataset.coverTransition).toBeUndefined());
  });

  it("has the old page's own cover give the name up while that page is captured", async () => {
    const own = picture();
    own.setAttribute("data-cover-target", "");
    own.setAttribute("src", "old.jpg");
    const source = picture();
    let update: (() => void | Promise<void>) | undefined;
    browser.startViewTransition = (callback) => {
      update = callback;
      return { finished: Promise.resolve() };
    };

    markCoverSource(source);
    withCoverTransition(() => own.setAttribute("src", "new.jpg"));

    expect(own.style.getPropertyValue("view-transition-name")).toBe("none");
    expect(source.style.getPropertyValue("view-transition-name")).toBe("work-cover");
    await update!();
    expect(own.style.getPropertyValue("view-transition-name")).toBe("");
    expect(source.style.getPropertyValue("view-transition-name")).toBe("");
  });

  it("waits for a cover the new page keeps to show its new picture", async () => {
    const own = picture();
    own.setAttribute("data-cover-target", "");
    own.setAttribute("src", "old.jpg");
    const source = picture();
    let update: (() => void | Promise<void>) | undefined;
    browser.startViewTransition = (callback) => {
      update = callback;
      return { finished: Promise.resolve() };
    };

    markCoverSource(source);
    withCoverTransition(() => {
      window.setTimeout(() => own.setAttribute("src", "new.jpg"), 60);
    });
    await update!();

    expect(own.getAttribute("src")).toBe("new.jpg");
  });
});
