import { Play, SquareCheck } from "lucide-react";
import { useRef, type KeyboardEvent as ReactKeyboardEvent } from "react";

import { usePresentation } from "../../preferences/PresentationProvider";

const SIDES = [
  { selecting: false, icon: Play, label: "media.play" },
  { selecting: true, icon: SquareCheck, label: "media.select.start" },
] as const;

/**
 * What a click in the files does: it plays, or it selects. It looks as the
 * Library's own switch of views does, but a side shows its word only under the
 * mouse or the keyboard.
 */
export function AudioSelectToggle({
  selecting,
  disabled,
  onChange,
}: {
  selecting: boolean;
  /** Nothing can be selected. */
  disabled: boolean;
  onChange: (selecting: boolean) => void;
}) {
  const { t } = usePresentation();
  const ref = useRef<HTMLDivElement>(null);
  const onKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (!["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"].includes(event.key)) return;
    event.preventDefault();
    event.stopPropagation();
    if (disabled) return;
    ref.current?.querySelector<HTMLElement>('[role="radio"][aria-checked="false"]')?.focus();
    onChange(!selecting);
  };
  return (
    <div
      ref={ref}
      className="library-view-switch audio-select-switch"
      role="radiogroup"
      aria-label={t("media.select.mode")}
      onKeyDown={onKeyDown}
    >
      {SIDES.map((side) => {
        const Icon = side.icon;
        const chosen = side.selecting === selecting;
        const label = t(side.label);
        return (
          <button
            key={side.label}
            type="button"
            role="radio"
            aria-checked={chosen}
            aria-label={label}
            tabIndex={chosen ? 0 : -1}
            disabled={disabled && side.selecting}
            onClick={() => {
              if (!chosen) onChange(side.selecting);
            }}
          >
            <Icon aria-hidden="true" />
            <span className="audio-select-word">
              <span data-other={t(side.selecting ? SIDES[0].label : SIDES[1].label)}>
                <span>{label}</span>
              </span>
            </span>
          </button>
        );
      })}
    </div>
  );
}
