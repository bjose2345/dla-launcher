import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
} from "react";

/** This near the edge of what scrolls, the list moves on under the row held. */
const EDGE = 40;
const FASTEST_STEP = 14;

interface Held {
  row: HTMLElement;
  scroller: HTMLElement | null;
  pointerId: number;
  from: number;
  to: number;
  startY: number;
  y: number;
  startScroll: number;
  frame: number;
}

/**
 * Moves a row of equal rows with the pointer. HTML drag and drop is no way
 * to do it: the window takes that for dropped files on Windows.
 */
export function useListReorder({
  count,
  rowHeight,
  covered,
  onMove,
}: {
  count: number;
  rowHeight: number;
  /** The height at the top of what scrolls that a bar covers. */
  covered: number;
  onMove: (from: number, to: number) => void;
}) {
  const heldRef = useRef<Held | null>(null);
  const [moving, setMoving] = useState<{ from: number; to: number } | null>(null);
  const onMoveRef = useRef(onMove);
  onMoveRef.current = onMove;

  const follow = useCallback(() => {
    const held = heldRef.current;
    if (!held) return;
    const scrolled = (held.scroller?.scrollTop ?? 0) - held.startScroll;
    const moved = Math.min(
      Math.max(held.y - held.startY + scrolled, -held.from * rowHeight),
      (count - 1 - held.from) * rowHeight,
    );
    held.row.style.transform = `translateY(${moved}px)`;
    const to = held.from + Math.round(moved / rowHeight);
    if (to === held.to) return;
    held.to = to;
    setMoving({ from: held.from, to });
  }, [count, rowHeight]);

  const release = useCallback((keep: boolean) => {
    const held = heldRef.current;
    if (!held) return;
    heldRef.current = null;
    cancelAnimationFrame(held.frame);
    held.row.style.transform = "";
    setMoving(null);
    if (keep && held.to !== held.from) onMoveRef.current(held.from, held.to);
  }, []);

  // Escape puts the row back and is not taken for leaving full screen.
  const active = moving !== null;
  useEffect(() => {
    if (!active) return undefined;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      release(false);
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [active, release]);
  useEffect(() => () => release(false), [release]);

  const onPointerDown = (event: ReactPointerEvent<HTMLElement>, from: number) => {
    const row = event.currentTarget.closest<HTMLElement>('[role="listitem"]');
    if (event.button !== 0 || heldRef.current || !row) return;
    const scroller = row.closest<HTMLElement>(".audio-player-panel");
    event.currentTarget.setPointerCapture?.(event.pointerId);
    const held: Held = {
      row, scroller, pointerId: event.pointerId, from, to: from,
      startY: event.clientY, y: event.clientY, startScroll: scroller?.scrollTop ?? 0, frame: 0,
    };
    heldRef.current = held;
    setMoving({ from, to: from });
    const scroll = () => {
      if (heldRef.current !== held) return;
      if (scroller) {
        const { top, bottom } = scroller.getBoundingClientRect();
        const above = top + covered + EDGE - held.y;
        const below = held.y - (bottom - EDGE);
        const past = above > 0 ? -above : Math.max(0, below);
        if (past !== 0) {
          scroller.scrollTop += Math.sign(past) * Math.min(FASTEST_STEP, Math.ceil(Math.abs(past) / 3));
          follow();
        }
      }
      held.frame = requestAnimationFrame(scroll);
    };
    held.frame = requestAnimationFrame(scroll);
  };

  const ofHeld = (event: ReactPointerEvent) => heldRef.current?.pointerId === event.pointerId;
  return {
    moving,
    onPointerDown,
    /** For the list: the pointer stays with the handle it went down on. */
    listeners: {
      onPointerMove: (event: ReactPointerEvent) => {
        if (!heldRef.current || !ofHeld(event)) return;
        heldRef.current.y = event.clientY;
        follow();
      },
      onPointerUp: (event: ReactPointerEvent) => {
        if (ofHeld(event)) release(true);
      },
      onPointerCancel: (event: ReactPointerEvent) => {
        if (ofHeld(event)) release(false);
      },
      onLostPointerCapture: (event: ReactPointerEvent) => {
        if (ofHeld(event)) release(false);
      },
    },
  };
}
