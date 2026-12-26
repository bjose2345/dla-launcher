// @vitest-environment jsdom

import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { installClipboardWriter } from "./clipboard";
import { useCopyFeedback } from "./useCopyFeedback";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  installClipboardWriter(() => Promise.reject(new Error("no clipboard in tests")));
});

describe("useCopyFeedback", () => {
  it("reports a copy for a moment and a refused copy a little longer", async () => {
    vi.useFakeTimers();
    const written: string[] = [];
    installClipboardWriter(async (text) => { written.push(text); });
    const view = renderHook(() => useCopyFeedback(300));
    const copy = (text: string) => act(async () => view.result.current.copy(text));
    const later = (ms: number) => act(() => void vi.advanceTimersByTime(ms));

    await copy("RJ01");
    expect(view.result.current.result).toBe("copied");
    expect(written).toEqual(["RJ01"]);
    later(299);
    expect(view.result.current.result).toBe("copied");
    later(1);
    expect(view.result.current.result).toBeNull();

    installClipboardWriter(() => Promise.reject(new Error("refused")));
    await copy("RJ02");
    expect(view.result.current.result).toBe("failed");
    later(1_299);
    expect(view.result.current.result).toBe("failed");
    later(1);
    expect(view.result.current.result).toBeNull();
  });
});
