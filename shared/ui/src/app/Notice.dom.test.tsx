// @vitest-environment jsdom

import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../preferences/PresentationProvider";
import { Notice } from "./Notice";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("Notice tones", () => {
  it("announces news politely, a problem at once, and keeps each tone's look", () => {
    render(
      <PresentationProvider>
        <Notice tone="info" title="Signed out" onClose={() => undefined} />
        <Notice tone="problem" title="Failed" onClose={() => undefined} />
        <Notice title="Saved" onClose={() => undefined} />
      </PresentationProvider>,
    );

    const statuses = screen.getAllByRole("status");
    expect(statuses.map((notice) => notice.className)).toEqual(["app-notice is-info", "app-notice is-success"]);
    expect(statuses.map((notice) => notice.textContent)).toEqual(["Signed out", "Saved"]);
    const problem = screen.getByRole("alert");
    expect(problem.textContent).toContain("Failed");
    expect(problem.className).toBe("app-notice is-problem");
  });

  it("closes news by itself like a success unless told to stay", () => {
    vi.useFakeTimers();
    const passing = vi.fn();
    const staying = vi.fn();
    render(
      <PresentationProvider>
        <Notice tone="info" title="Passing" onClose={passing} />
        <Notice tone="info" title="Staying" stay onClose={staying} />
      </PresentationProvider>,
    );

    act(() => {
      vi.advanceTimersByTime(10_000);
    });

    expect(passing).toHaveBeenCalledTimes(1);
    expect(staying).not.toHaveBeenCalled();
  });
});
