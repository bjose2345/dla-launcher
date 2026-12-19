import { Fragment, useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";

import type { MessageKey } from "../preferences/preferences";
import { usePresentation } from "../preferences/PresentationProvider";
import { ariaKeyShortcuts, formatCombo } from "../preferences/keyBindings";
import { placeAnchoredPopover } from "./AnchoredPopover";
import {
  availableTextFieldCommands,
  captureTextField,
  runTextFieldCommand,
  textFieldOf,
  type TextFieldCommand,
  type TextFieldTarget,
} from "./textFieldEditing";

const PRESS_BLUR_GRACE_MS = 250;

const items: ReadonlyArray<{ command: TextFieldCommand; label: MessageKey; combo: string }> = [
  { command: "cut", label: "textFieldMenu.cut", combo: "ctrl+x" },
  { command: "copy", label: "textFieldMenu.copy", combo: "ctrl+c" },
  { command: "paste", label: "textFieldMenu.paste", combo: "ctrl+v" },
  { command: "selectAll", label: "textFieldMenu.selectAll", combo: "ctrl+a" },
];

interface OpenMenu {
  target: TextFieldTarget;
  enabled: Record<TextFieldCommand, boolean>;
  anchor: { top: number; right: number; bottom: number; left: number; width: number; height: number };
}

/**
 * Cut, Copy, Paste and Select all for the text field under a right-click, or
 * the focused one on the Menu key or Shift+F10 (ADR 0105). The browser's own
 * menu stays blocked. The field keeps the focus and its selection while the
 * menu is open, so the menu takes its keys from the window before anything
 * else does. Mount it once, before the routes.
 */
export function TextFieldMenu() {
  const { t } = usePresentation();
  const [menu, setMenu] = useState<OpenMenu | null>(null);
  const [active, setActive] = useState(-1);
  const menuRef = useRef<HTMLDivElement>(null);
  const openRef = useRef<OpenMenu | null>(null);
  const activeRef = useRef(-1);
  const lastPressAt = useRef(Number.NEGATIVE_INFINITY);

  const activate = useCallback((index: number) => {
    activeRef.current = index;
    setActive(index);
  }, []);

  const close = useCallback(() => {
    openRef.current = null;
    setMenu(null);
    activate(-1);
  }, [activate]);

  const choose = useCallback((command: TextFieldCommand) => {
    const current = openRef.current;
    if (!current?.enabled[command]) return;
    close();
    void runTextFieldCommand(current.target, command).catch(() => undefined);
  }, [close]);

  useEffect(() => {
    const open = (field: HTMLElement, anchor: OpenMenu["anchor"], fromKeyboard: boolean) => {
      const enabled = availableTextFieldCommands(field);
      const next = { target: captureTextField(field), enabled, anchor };
      openRef.current = next;
      setMenu(next);
      activate(fromKeyboard ? items.findIndex((item) => enabled[item.command]) : -1);
    };
    const onContextMenu = (event: MouseEvent) => {
      const field = textFieldOf(event.target);
      if (!field) return;
      event.preventDefault();
      if (event.button === 2) open(field, pointAnchor(event.clientX, event.clientY), false);
      else open(field, fieldAnchor(field), true);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.isComposing) return;
      if (event.key === "ContextMenu" || (event.key === "F10" && event.shiftKey && !event.ctrlKey && !event.altKey)) {
        const field = textFieldOf(document.activeElement);
        if (!field) return;
        consume(event);
        open(field, fieldAnchor(field), true);
        return;
      }
      const current = openRef.current;
      if (!current) return;
      const enabledIndexes = items.flatMap((item, index) => current.enabled[item.command] ? [index] : []);
      const step = (direction: 1 | -1) => {
        if (!enabledIndexes.length) return;
        const position = enabledIndexes.indexOf(activeRef.current);
        const next = position === -1
          ? direction === 1 ? 0 : enabledIndexes.length - 1
          : (position + direction + enabledIndexes.length) % enabledIndexes.length;
        activate(enabledIndexes[next]!);
      };
      switch (event.key) {
        case "ArrowDown":
          consume(event);
          step(1);
          break;
        case "ArrowUp":
          consume(event);
          step(-1);
          break;
        case "Home":
        case "End":
          consume(event);
          if (enabledIndexes.length) activate(enabledIndexes[event.key === "Home" ? 0 : enabledIndexes.length - 1]!);
          break;
        case "Enter":
        case " ": {
          consume(event);
          const item = items[activeRef.current];
          if (item) choose(item.command);
          else close();
          break;
        }
        case "Escape":
        case "Tab":
          consume(event);
          close();
          break;
        case "Shift":
        case "Control":
        case "Alt":
        case "Meta":
          break;
        default:
          close();
      }
    };
    const onPress = (event: PointerEvent) => {
      lastPressAt.current = performance.now();
      if (!openRef.current) return;
      if (event.target instanceof Node && menuRef.current?.contains(event.target)) return;
      close();
    };
    window.addEventListener("contextmenu", onContextMenu, true);
    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("pointerdown", onPress, true);
    return () => {
      window.removeEventListener("contextmenu", onContextMenu, true);
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("pointerdown", onPress, true);
    };
  }, [activate, choose, close]);

  useEffect(() => {
    if (!menu) return undefined;
    let leaving: number | undefined;
    const onScroll = (event: Event) => {
      if (event.target instanceof Node && menuRef.current?.contains(event.target)) return;
      close();
    };
    const onFocusIn = (event: FocusEvent) => {
      if (event.target === menu.target.field) return;
      if (event.target instanceof Node && menuRef.current?.contains(event.target)) return;
      close();
    };
    // Chromium embedded under GTK (the CEF runtime) blurs the page for a
    // moment on every press, the right-click that opened the menu included.
    // Only a blur with no press near it is the player leaving the window.
    const onBlur = () => {
      if (performance.now() - lastPressAt.current < PRESS_BLUR_GRACE_MS) return;
      window.clearTimeout(leaving);
      leaving = window.setTimeout(close, PRESS_BLUR_GRACE_MS);
    };
    const onFocus = () => window.clearTimeout(leaving);
    document.addEventListener("scroll", onScroll, true);
    document.addEventListener("focusin", onFocusIn, true);
    window.addEventListener("resize", close);
    window.addEventListener("blur", onBlur);
    window.addEventListener("focus", onFocus);
    return () => {
      window.clearTimeout(leaving);
      document.removeEventListener("scroll", onScroll, true);
      document.removeEventListener("focusin", onFocusIn, true);
      window.removeEventListener("resize", close);
      window.removeEventListener("blur", onBlur);
      window.removeEventListener("focus", onFocus);
    };
  }, [close, menu]);

  useLayoutEffect(() => {
    const element = menuRef.current;
    if (!menu || !element) return;
    const bounds = element.getBoundingClientRect();
    const viewport = window.visualViewport;
    const position = placeAnchoredPopover(
      menu.anchor,
      { width: bounds.width, height: bounds.height },
      {
        top: viewport?.offsetTop ?? 0,
        left: viewport?.offsetLeft ?? 0,
        width: viewport?.width ?? window.innerWidth,
        height: viewport?.height ?? window.innerHeight,
      },
      { gap: 2, padding: 8 },
    );
    element.style.top = `${position.top}px`;
    element.style.left = `${position.left}px`;
    element.style.maxHeight = `${position.maxHeight}px`;
    element.style.visibility = "visible";
  }, [menu]);

  if (!menu) return null;
  // While an element is fullscreen only what is inside it can be seen.
  const container = document.fullscreenElement instanceof HTMLElement ? document.fullscreenElement : document.body;
  return createPortal(
    <div
      ref={menuRef}
      className="app-action-menu app-text-field-menu"
      role="menu"
      aria-label={t("textFieldMenu.label")}
      style={{ position: "fixed", top: 0, left: 0, zIndex: "var(--layer-menu)", visibility: "hidden" }}
      onMouseDown={(event) => event.preventDefault()}
      onContextMenu={(event) => event.preventDefault()}
    >
      {items.map((item, index) => (
        <Fragment key={item.command}>
          {item.command === "selectAll" ? <div className="app-text-field-menu-separator" role="separator" /> : null}
          <button
            type="button"
            role="menuitem"
            tabIndex={-1}
            disabled={!menu.enabled[item.command]}
            data-active={index === active || undefined}
            aria-keyshortcuts={ariaKeyShortcuts([item.combo])}
            onPointerMove={() => {
              if (menu.enabled[item.command] && activeRef.current !== index) activate(index);
            }}
            onClick={() => choose(item.command)}
          >
            <span>{t(item.label)}</span>
            <kbd>{formatCombo(item.combo)}</kbd>
          </button>
        </Fragment>
      ))}
    </div>,
    container,
  );
}

function consume(event: KeyboardEvent): void {
  event.preventDefault();
  event.stopImmediatePropagation();
}

function pointAnchor(x: number, y: number): OpenMenu["anchor"] {
  return { top: y, right: x, bottom: y, left: x, width: 0, height: 0 };
}

function fieldAnchor(field: HTMLElement): OpenMenu["anchor"] {
  const { top, right, bottom, left, width, height } = field.getBoundingClientRect();
  return { top, right, bottom, left, width, height };
}
