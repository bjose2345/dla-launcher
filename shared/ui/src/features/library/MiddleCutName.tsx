import { useEffect, useRef, useState } from "react";

import { AnchoredPopover } from "../../app/AnchoredPopover";

/** The end of a long name that stays in sight: folders of one work often differ only there. */
const KEPT_END = 7;
const TOOLTIP_DELAY_MS = 500;
const TOOLTIP_WIDTH = 420;

function splitName(name: string): [string, string] {
  const letters = [...name];
  return letters.length <= KEPT_END * 2
    ? [name, ""]
    : [letters.slice(0, -KEPT_END).join(""), letters.slice(-KEPT_END).join("")];
}

/** The parts of a name whose middle gives way, or what is before and after `mark` where it has one. */
export function CutName({ name, mark = null }: { name: string; mark?: readonly [number, number] | null }) {
  const [start, end] = splitName(mark ? name.slice(mark[1]) : name);
  const cut = mark !== null || end !== "";
  // What is right after the mark stays whole where it is short.
  const short = mark !== null && end === "";
  return (
    <>
      {cut ? <span className="middle-cut-name-whole">{name}</span> : null}
      {mark ? <span aria-hidden="true">{name.slice(0, mark[0])}</span> : null}
      {mark ? <mark aria-hidden="true">{name.slice(...mark)}</mark> : null}
      {start ? <span aria-hidden={cut ? true : undefined} className={short ? "is-end" : undefined}>{start}</span> : null}
      {end ? <span aria-hidden="true" className="is-end">{end}</span> : null}
    </>
  );
}

/**
 * A name that loses its middle where it does not fit, and shows all of it,
 * with `detail` below, while the mouse rests on it. The engine's own tooltip
 * is cut off at the edge of the window.
 */
export function MiddleCutName({
  name,
  detail,
  mark,
}: {
  name: string;
  detail?: string | null;
  /** The part of it that was searched for, which is never cut away. */
  mark?: readonly [number, number] | null;
}) {
  const anchorRef = useRef<HTMLElement>(null);
  const timerRef = useRef<ReturnType<typeof setTimeout>>(undefined);
  const [open, setOpen] = useState(false);
  const close = () => {
    clearTimeout(timerRef.current);
    setOpen(false);
  };
  useEffect(() => () => clearTimeout(timerRef.current), []);
  return (
    <strong
      ref={anchorRef}
      className="middle-cut-name"
      onPointerEnter={(event) => {
        if (event.pointerType === "touch" || event.buttons !== 0) return;
        clearTimeout(timerRef.current);
        timerRef.current = setTimeout(() => setOpen(true), TOOLTIP_DELAY_MS);
      }}
      onPointerLeave={close}
      onPointerDown={close}
    >
      <CutName name={name} mark={mark} />
      {open ? (
        <AnchoredPopover
          anchorRef={anchorRef}
          className="middle-cut-name-tooltip"
          role="tooltip"
          gap={6}
          viewportPadding={8}
          maximumWidth={TOOLTIP_WIDTH}
          onClose={close}
        >
          {name}
          {detail ? <small>{detail}</small> : null}
        </AnchoredPopover>
      ) : null}
    </strong>
  );
}
