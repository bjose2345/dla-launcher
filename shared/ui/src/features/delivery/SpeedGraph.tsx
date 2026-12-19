import { useReducedMotion } from "motion/react";

import type { RatePoint } from "./transferHistory";

const WIDTH = 240;
const HEIGHT = 56;
/** Where less motion is asked for, the line moves on every fifth second only. */
const CALM_MS = 5_000;

/**
 * The download speed over time, from measured points only. A pause or a
 * stall leaves a gap. The numbers beside it say the same in words, so screen
 * readers skip it.
 */
export function SpeedGraph({ points, step }: { points: readonly RatePoint[]; step: number }) {
  const reduced = useReducedMotion();
  const last = points.at(-1);
  const cutoff = reduced && last ? Math.floor(last.at / CALM_MS) * CALM_MS : Number.POSITIVE_INFINITY;
  const drawn = points.filter((point) => point.at <= cutoff);
  const first = drawn[0];
  const end = drawn.at(-1);
  const highest = Math.max(...drawn.map((point) => point.rate), 0);
  const segments: RatePoint[][] = [];
  for (const [index, point] of drawn.entries()) {
    const previous = drawn[index - 1];
    if (!previous || point.at - previous.at > step * 2.5) segments.push([]);
    segments.at(-1)!.push(point);
  }
  const span = first && end ? end.at - first.at : 0;
  const x = (point: RatePoint) => (span > 0 ? ((point.at - first!.at) / span) * WIDTH : WIDTH);
  const y = (point: RatePoint) => HEIGHT - (highest > 0 ? (point.rate / highest) * (HEIGHT - 4) : 0);
  const shapes = span > 0 && highest > 0 ? segments.filter((segment) => segment.length > 1) : [];

  return (
    <svg
      className="downloads-graph"
      viewBox={`0 0 ${WIDTH} ${HEIGHT}`}
      preserveAspectRatio="none"
      aria-hidden="true"
      focusable="false"
    >
      {shapes.map((segment) => {
        const line = segment.map((point, index) => `${index === 0 ? "M" : "L"}${x(point).toFixed(1)},${y(point).toFixed(1)}`).join("");
        const area = `${line}L${x(segment.at(-1)!).toFixed(1)},${HEIGHT}L${x(segment[0]!).toFixed(1)},${HEIGHT}Z`;
        return (
          <g key={segment[0]!.at}>
            <path className="downloads-graph-area" d={area} />
            <path className="downloads-graph-line" d={line} />
          </g>
        );
      })}
    </svg>
  );
}
