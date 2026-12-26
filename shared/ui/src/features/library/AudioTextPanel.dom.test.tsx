// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { ComponentProps } from "react";
import { afterEach, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import { AudioTextPanel } from "./AudioTextPanel";
import type { TextLine } from "./audioSubtitles";

afterEach(cleanup);

/** Lines that say when they are read, which is when their row renders. */
function countedLines(count: number) {
  const rendered: number[] = [];
  const lines = Array.from({ length: count }, (_, at): TextLine => {
    const rows = [{ text: `Line ${at}`, lang: "en", small: false, reading: null }];
    return {
      startMs: at * 1_000,
      endMs: (at + 1) * 1_000,
      get rows() {
        rendered.push(at);
        return rows;
      },
    } as unknown as TextLine;
  });
  return { lines, renderedSince: () => rendered.splice(0) };
}

function panel(props: Partial<ComponentProps<typeof AudioTextPanel>> & { lines: TextLine[] }) {
  return (
    <PresentationProvider>
      <AudioTextPanel showing={-1} disabled={false} onSeek={() => undefined} {...props} />
    </PresentationProvider>
  );
}

const marked = () => [...document.querySelectorAll("[aria-current]")].map((line) => line.textContent);

it("renders only the line left and the line reached as the voice moves on", () => {
  const { lines, renderedSince } = countedLines(200);
  const view = render(panel({ lines, showing: 3 }));
  renderedSince();

  view.rerender(panel({ lines, showing: 4, onSeek: () => undefined }));

  expect(renderedSince().sort()).toEqual([3, 4]);
  expect(marked()).toEqual(["0:04Line 4"]);

  view.rerender(panel({ lines, showing: 4, onSeek: () => undefined }));
  expect(renderedSince()).toEqual([]);

  view.rerender(panel({ lines, showing: 150 }));
  expect(renderedSince().sort((left, right) => left - right)).toEqual([4, 150]);

  view.rerender(panel({ lines, showing: -1 }));
  expect(renderedSince()).toEqual([150]);
  expect(marked()).toEqual([]);
});

it("starts from a line, and moves between lines, as the player stands now", () => {
  const { lines } = countedLines(3);
  const before = vi.fn();
  const now = vi.fn();
  const view = render(panel({ lines, onSeek: before }));
  view.rerender(panel({ lines, onSeek: now }));

  const second = screen.getByRole("button", { name: /Line 1/ });
  fireEvent.click(second);
  expect(now).toHaveBeenCalledWith(1_000);
  expect(before).not.toHaveBeenCalled();

  second.focus();
  fireEvent.keyDown(second, { key: "ArrowDown" });
  expect(document.activeElement).toBe(screen.getByRole("button", { name: /Line 2/ }));
  fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
  expect(document.activeElement).toBe(screen.getByRole("button", { name: /Line 2/ }));
});

it("renders every line when what they all show changes", () => {
  const { lines, renderedSince } = countedLines(3);
  const view = render(panel({ lines, showing: 0 }));
  renderedSince();

  view.rerender(panel({ lines, showing: 0, disabled: true }));

  expect(renderedSince()).toEqual([0, 1, 2]);
  expect(screen.getAllByRole<HTMLButtonElement>("button").every((line) => line.disabled)).toBe(true);
});
