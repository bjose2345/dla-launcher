import { useCallback, useEffect, useMemo, useRef, useState, type RefObject } from "react";

import { fullscreenElement } from "../../app/fullscreenElement";
import type { LibraryGateway } from "./types";

/** How long a player's controls stay once nothing calls for them. */
export const CONTROLS_HIDE_DELAY_MS = 2_600;

export interface PageFullscreen {
  /** Whether this webview can show the page full screen. */
  supported: boolean;
  active: boolean;
  toggle: () => Promise<void>;
  /** Leaves full screen, and settles once it is left; nothing to do otherwise. */
  leave: () => Promise<void>;
}

function frameOf(root: HTMLElement | null): HTMLElement | null {
  return root?.closest<HTMLElement>(".reader-overlay, .app-frame") ?? root;
}

/**
 * A page's full screen: the reader's overlay for a reader, the app's frame for
 * a player, so the bottom bar comes with the page. With `enterWindow` the app's window goes full screen and the
 * frame, which fills the window, is marked `data-fullscreen`; without it the
 * page's own Fullscreen API does, which each webview turns into the window's
 * full screen. It is given back when the page goes, and when a window of the
 * app opens outside the frame (the search, the question before closing).
 */
export function usePageFullscreen(
  rootRef: RefObject<HTMLElement | null>,
  enterWindow?: LibraryGateway["enterWindowFullscreen"],
): PageFullscreen {
  const [active, setActive] = useState(false);
  const heldRef = useRef<{ frame: HTMLElement; giveBack: () => Promise<void> } | null>(null);
  const enteringRef = useRef(false);

  useEffect(() => {
    const onChange = () => {
      const frame = frameOf(rootRef.current);
      setActive(frame !== null && document.fullscreenElement === frame);
    };
    document.addEventListener("fullscreenchange", onChange);
    return () => document.removeEventListener("fullscreenchange", onChange);
  }, [rootRef]);

  const leave = useCallback(async () => {
    const held = heldRef.current;
    if (held) {
      heldRef.current = null;
      delete held.frame.dataset.fullscreen;
      setActive(false);
      await held.giveBack().catch(() => undefined);
      return;
    }
    const frame = frameOf(rootRef.current);
    if (!frame || document.fullscreenElement !== frame) return;
    await document.exitFullscreen().catch(() => undefined);
  }, [rootRef]);

  const toggle = useCallback(async () => {
    const frame = frameOf(rootRef.current);
    if (!frame || enteringRef.current) return;
    if (heldRef.current || document.fullscreenElement) {
      await leave();
    } else if (enterWindow) {
      enteringRef.current = true;
      try {
        const giveBack = await enterWindow(() => void leave());
        // The page may be gone by the time the window has changed.
        if (!rootRef.current) {
          await giveBack();
          return;
        }
        heldRef.current = { frame, giveBack };
        frame.dataset.fullscreen = "";
        setActive(true);
      } catch {
        // The window stays as it is.
      } finally {
        enteringRef.current = false;
      }
    } else {
      await frame.requestFullscreen().catch(() => undefined);
      if (!rootRef.current && document.fullscreenElement === frame) {
        await document.exitFullscreen().catch(() => undefined);
      }
    }
  }, [enterWindow, leave, rootRef]);

  const activeRef = useRef(active);
  activeRef.current = active;
  useEffect(() => () => {
    const held = heldRef.current;
    if (held) {
      heldRef.current = null;
      delete held.frame.dataset.fullscreen;
      void held.giveBack().catch(() => undefined);
    } else if (activeRef.current && document.fullscreenElement) {
      void document.exitFullscreen().catch(() => undefined);
    }
  }, []);

  useEffect(() => {
    if (!active) return undefined;
    const onFocus = (event: FocusEvent) => {
      const frame = fullscreenElement();
      if (frame && event.target instanceof Element && !frame.contains(event.target)) void leave();
    };
    document.addEventListener("focusin", onFocus);
    return () => document.removeEventListener("focusin", onFocus);
  }, [active, leave]);

  const supported = Boolean(enterWindow) || Boolean(document.fullscreenEnabled);
  return useMemo(() => ({ supported, active, toggle, leave }), [active, leave, supported, toggle]);
}

/**
 * Whether a player shows its controls: they leave a moment after the last
 * sign of the user while `hides`, unless `held` says they are in use, and
 * `reveal` brings them back. In full screen the bottom bar lies over the
 * picture outside the page, so there the whole document's pointer and keys
 * reveal them.
 */
export function useControlsReveal({
  hides,
  fullscreen,
  held,
}: {
  hides: boolean;
  fullscreen: boolean;
  /** Told the element the pointer was last seen over in full screen. */
  held: (pointer: Element | null) => boolean;
}): { visible: boolean; reveal: () => void } {
  const [visible, setVisible] = useState(true);
  const timerRef = useRef<number | undefined>(undefined);
  const pointerRef = useRef<Element | null>(null);
  const heldRef = useRef(held);
  heldRef.current = held;

  const reveal = useCallback(() => {
    setVisible(true);
    window.clearTimeout(timerRef.current);
    if (!hides) return;
    const hide = () => {
      if (heldRef.current(pointerRef.current)) timerRef.current = window.setTimeout(hide, CONTROLS_HIDE_DELAY_MS);
      else setVisible(false);
    };
    timerRef.current = window.setTimeout(hide, CONTROLS_HIDE_DELAY_MS);
  }, [hides]);

  useEffect(() => {
    reveal();
    return () => window.clearTimeout(timerRef.current);
  }, [reveal]);

  useEffect(() => {
    if (!fullscreen) return undefined;
    let last: { x: number; y: number } | null = null;
    const onPointer = (event: MouseEvent) => {
      // Webviews send a move of their own when what lies under a still
      // pointer changes, as it does when the controls leave.
      const still = event.type === "mousemove" && last?.x === event.screenX && last.y === event.screenY;
      last = { x: event.screenX, y: event.screenY };
      pointerRef.current = event.target instanceof Element ? event.target : null;
      if (!still) reveal();
    };
    const onLeave = () => {
      pointerRef.current = null;
    };
    document.addEventListener("mousemove", onPointer);
    document.addEventListener("pointerdown", onPointer);
    document.documentElement.addEventListener("mouseleave", onLeave);
    window.addEventListener("wheel", reveal, { passive: true });
    window.addEventListener("keydown", reveal, true);
    return () => {
      pointerRef.current = null;
      document.removeEventListener("mousemove", onPointer);
      document.removeEventListener("pointerdown", onPointer);
      document.documentElement.removeEventListener("mouseleave", onLeave);
      window.removeEventListener("wheel", reveal);
      window.removeEventListener("keydown", reveal, true);
    };
  }, [fullscreen, reveal]);

  return { visible, reveal };
}
