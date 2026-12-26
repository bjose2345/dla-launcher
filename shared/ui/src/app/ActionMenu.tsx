import { MoreHorizontal } from "lucide-react";
import { useRef, useState, type MouseEvent } from "react";

import { AnchoredPopover } from "./AnchoredPopover";

export interface ActionMenuItem {
  label: string;
  /** Gets the menu's button, for an action that starts from where the item is on screen. */
  onSelect: (anchor: HTMLElement | null) => void;
  danger?: boolean;
}

/** A "···" button that opens a short list of actions for one item. */
export function ActionMenu({
  label,
  items,
  className,
  disabled = false,
}: {
  /** Names the item, such as "More for KUMQUAT MOTHS". */
  label: string;
  items: ActionMenuItem[];
  className?: string;
  disabled?: boolean;
}) {
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const toggle = (event: MouseEvent) => {
    event.stopPropagation();
    setOpen((current) => !current);
  };

  return (
    <>
      <button
        ref={button}
        className={`app-action-menu-button${className ? ` ${className}` : ""}`}
        type="button"
        aria-haspopup="menu"
        aria-expanded={open}
        aria-label={label}
        title={label}
        disabled={disabled}
        onClick={toggle}
      >
        <MoreHorizontal aria-hidden="true" />
      </button>
      {open ? (
        <AnchoredPopover
          anchorRef={button}
          className="app-action-menu"
          role="menu"
          ariaLabel={label}
          align="end"
          gap={6}
          maximumWidth={260}
          minimumWidth={200}
          onClose={() => setOpen(false)}
          onClick={(event) => event.stopPropagation()}
        >
          {items.map((item) => (
            <button
              className={item.danger ? "is-danger" : undefined}
              type="button"
              role="menuitem"
              key={item.label}
              onClick={() => {
                setOpen(false);
                item.onSelect(button.current);
              }}
            >
              {item.label}
            </button>
          ))}
        </AnchoredPopover>
      ) : null}
    </>
  );
}
