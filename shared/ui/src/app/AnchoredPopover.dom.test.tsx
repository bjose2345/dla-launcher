// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useRef, useState } from "react";

import { AnchoredPopover, placeAnchoredPopover } from "./AnchoredPopover";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("placeAnchoredPopover", () => {
  it("keeps a centered calendar inside the horizontal viewport edges", () => {
    const position = placeAnchoredPopover(
      rectangle({ left: 290, top: 30, width: 40, height: 40 }),
      { width: 310, height: 220 },
      { top: 0, left: 0, width: 360, height: 640 },
      { align: "center" },
    );

    expect(position.left).toBe(38);
    expect(position.left + 310).toBe(348);
  });

  it("flips above the trigger when the lower edge has less room", () => {
    const position = placeAnchoredPopover(
      rectangle({ left: 120, top: 500, width: 40, height: 40 }),
      { width: 220, height: 260 },
      { top: 0, left: 0, width: 800, height: 600 },
      { gap: 8 },
    );

    expect(position.side).toBe("top");
    expect(position.top).toBe(232);
    expect(position.maxHeight).toBe(480);
  });

  it("uses visual viewport offsets while aligning to the end", () => {
    const position = placeAnchoredPopover(
      rectangle({ left: 650, top: 300, width: 40, height: 40 }),
      { width: 240, height: 100 },
      { top: 200, left: 400, width: 300, height: 400 },
      { align: "end" },
    );

    expect(position.left).toBe(448);
    expect(position.top).toBe(348);
  });
});

describe("AnchoredPopover", () => {
  it("portals out of clipping containers and closes from an outside pointer", () => {
    vi.stubGlobal("innerWidth", 360);
    vi.stubGlobal("innerHeight", 300);
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      if (this.getAttribute("aria-label") === "Open calendar") {
        return domRectangle({ left: 290, top: 40, width: 40, height: 40 });
      }
      if (this.getAttribute("role") === "dialog") {
        return domRectangle({ left: 0, top: 0, width: 310, height: 260 });
      }
      return domRectangle({ left: 0, top: 0, width: 0, height: 0 });
    });

    render(<PopoverHarness />);

    const popover = screen.getByRole("dialog", { name: "Calendar" });
    expect(popover.parentElement).toBe(document.body);
    expect(popover.style.position).toBe("fixed");
    expect(popover.style.zIndex).toBe("var(--layer-menu)");
    expect(popover.style.visibility).toBe("visible");
    expect(popover.style.left).toBe("38px");

    fireEvent.pointerDown(document.body);
    expect(screen.queryByRole("dialog", { name: "Calendar" })).toBeNull();
  });

  it("mounts inside the fullscreen element, which the top layer paints over the body", () => {
    const stage = document.createElement("div");
    document.body.append(stage);
    Object.defineProperty(document, "fullscreenElement", { configurable: true, get: () => stage });
    try {
      render(<PopoverHarness />, { container: stage });
      const popover = screen.getByRole("dialog", { name: "Calendar" });
      expect(popover.parentElement).toBe(stage);
    } finally {
      Object.defineProperty(document, "fullscreenElement", { configurable: true, get: () => null });
      stage.remove();
    }
  });

  it("stays open through the blur the Chromium runtime sends around a press", () => {
    vi.useFakeTimers();
    try {
      render(<PopoverHarness />);
      const popover = screen.getByRole("dialog", { name: "Calendar" });

      fireEvent.pointerDown(popover);
      fireEvent.blur(window);
      act(() => {
        vi.advanceTimersByTime(1000);
      });
      expect(screen.queryByRole("dialog", { name: "Calendar" })).not.toBeNull();

      vi.advanceTimersByTime(1000);
      fireEvent.blur(window);
      vi.advanceTimersByTime(2);
      fireEvent.pointerDown(popover);
      act(() => {
        vi.advanceTimersByTime(1000);
      });
      expect(screen.queryByRole("dialog", { name: "Calendar" })).not.toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("closes when the window loses focus with no press near it", () => {
    vi.useFakeTimers();
    try {
      render(<PopoverHarness />);

      fireEvent.blur(window);
      expect(screen.queryByRole("dialog", { name: "Calendar" })).not.toBeNull();
      act(() => {
        vi.advanceTimersByTime(300);
      });
      expect(screen.queryByRole("dialog", { name: "Calendar" })).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });
});

function PopoverHarness() {
  const anchorRef = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(true);
  return (
    <div style={{ overflow: "hidden" }}>
      <button ref={anchorRef} type="button" aria-label="Open calendar">Open</button>
      {open ? (
        <AnchoredPopover
          anchorRef={anchorRef}
          role="dialog"
          ariaLabel="Calendar"
          align="center"
          onClose={() => setOpen(false)}
        >
          Calendar contents
        </AnchoredPopover>
      ) : null}
    </div>
  );
}

function rectangle({
  left,
  top,
  width,
  height,
}: {
  left: number;
  top: number;
  width: number;
  height: number;
}) {
  return { left, top, width, height, right: left + width, bottom: top + height };
}

function domRectangle(values: Parameters<typeof rectangle>[0]): DOMRect {
  const bounds = rectangle(values);
  return {
    ...bounds,
    x: bounds.left,
    y: bounds.top,
    toJSON: () => bounds,
  };
}
