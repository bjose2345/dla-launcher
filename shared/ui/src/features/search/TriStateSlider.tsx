import { Ban, Check, Minus } from "lucide-react";
import { useRef, type KeyboardEvent, type ReactNode } from "react";

import { useResizeObserver } from "../../app/useResizeObserver";

/** Left, center and right: the negative, any and positive states of a
 *  yes-or-no filter, as on the website. */
export type TriValue = "without" | "any" | "with";

const ORDER: TriValue[] = ["without", "any", "with"];
const STATE_ICON = [Ban, Minus, Check];

/**
 * The website's tri-state filter pill: icon and label, then a three-zone
 * track whose chosen zone names its state in a word while the other two
 * show only their icons. `accent` colors the positive end and `negAccent`
 * the negative one (green for DRM-free, where the negative state is the
 * wanted one), so the value shows in word and color alike.
 */
export function TriStateSlider({
  value,
  onChange,
  icon,
  label,
  stateLabels,
  accent = "primary",
  negAccent = "error",
}: {
  value: TriValue;
  onChange: (next: TriValue) => void;
  /** Shown before the label. */
  icon?: ReactNode;
  /** The group's visible and accessible name. */
  label: string;
  /** The words for without, any and with. */
  stateLabels: [string, string, string];
  accent?: "primary" | "warning";
  negAccent?: "error" | "success";
}) {
  const index = ORDER.indexOf(value);
  const activeZone = useRef<HTMLButtonElement | null>(null);
  const thumb = useRef<HTMLSpanElement>(null);

  // The chosen zone widens while its word appears, so each of its size
  // changes moves the thumb onto it again, frame by frame while it grows.
  useResizeObserver(activeZone, (zone) => {
    if (!thumb.current) return;
    thumb.current.style.left = `${zone.offsetLeft}px`;
    thumb.current.style.width = `${zone.offsetWidth}px`;
  }, [index]);

  const commit = (next: number) => {
    const clamped = Math.max(0, Math.min(ORDER.length - 1, next));
    const state = ORDER[clamped];
    if (state && state !== value) onChange(state);
  };
  const handleKeyDown = (event: KeyboardEvent) => {
    const next = event.key === "ArrowLeft" || event.key === "ArrowDown"
      ? index - 1
      : event.key === "ArrowRight" || event.key === "ArrowUp"
        ? index + 1
        : event.key === "Home"
          ? 0
          : event.key === "End"
            ? ORDER.length - 1
            : null;
    if (next === null) return;
    event.preventDefault();
    commit(next);
  };

  return (
    <div
      className="catalog-timeline-basis search-tri-state"
      data-value={value}
      data-accent={accent}
      data-neg-accent={negAccent}
    >
      {icon}
      <small>{label}</small>
      <div
        className="search-tri-state-track"
        role="radiogroup"
        aria-label={label}
        tabIndex={0}
        onKeyDown={handleKeyDown}
      >
        <span ref={thumb} className="search-tri-state-thumb" aria-hidden="true" />
        {ORDER.map((state, zone) => {
          const ZoneIcon = STATE_ICON[zone] ?? Minus;
          const active = zone === index;
          return (
            <button
              ref={active ? activeZone : undefined}
              className={`search-tri-state-zone ${active ? "active" : ""}`}
              type="button"
              role="radio"
              aria-checked={active}
              aria-label={stateLabels[zone]}
              title={stateLabels[zone]}
              tabIndex={-1}
              onClick={() => commit(zone)}
              key={state}
            >
              <ZoneIcon aria-hidden="true" />
              <span>{stateLabels[zone]}</span>
            </button>
          );
        })}
      </div>
    </div>
  );
}
