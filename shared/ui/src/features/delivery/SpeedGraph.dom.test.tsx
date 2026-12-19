// @vitest-environment jsdom

import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { SpeedGraph } from "./SpeedGraph";

const motion = vi.hoisted(() => ({ reduced: false }));
vi.mock("motion/react", () => ({ useReducedMotion: () => motion.reduced }));

afterEach(() => {
  cleanup();
  motion.reduced = false;
});

const points = (from: number, rates: number[]) => rates.map((rate, index) => ({ at: from + index * 1000, rate }));

function lines(): string[] {
  return [...document.querySelectorAll(".downloads-graph-line")].map((line) => line.getAttribute("d") ?? "");
}

describe("SpeedGraph", () => {
  it("draws measured points only, hidden from screen readers", () => {
    render(<SpeedGraph points={points(0, [10, 20, 30])} step={1000} />);

    const graph = document.querySelector("svg.downloads-graph")!;
    expect(graph.getAttribute("aria-hidden")).toBe("true");
    expect(lines()).toHaveLength(1);
    expect(lines()[0]!.match(/[ML]/g)).toHaveLength(3);
  });

  it("leaves a gap where nothing was measured", () => {
    render(<SpeedGraph points={[...points(0, [10, 20, 30]), ...points(60_000, [10, 20])]} step={1000} />);

    expect(lines()).toHaveLength(2);
  });

  it("draws nothing before two points are there", () => {
    render(<SpeedGraph points={points(0, [10])} step={1000} />);

    expect(lines()).toEqual([]);
  });

  it("moves on every fifth second only where less motion is asked for", () => {
    motion.reduced = true;
    const { rerender } = render(<SpeedGraph points={points(1000, [10, 20, 30, 40, 50])} step={1000} />);
    const before = lines();
    expect(before).toHaveLength(1);

    rerender(<SpeedGraph points={points(1000, [10, 20, 30, 40, 50, 60, 70])} step={1000} />);
    expect(lines()).toEqual(before);

    rerender(<SpeedGraph points={points(1000, [10, 20, 30, 40, 50, 60, 70, 80, 90, 100])} step={1000} />);
    expect(lines()).not.toEqual(before);
  });
});
