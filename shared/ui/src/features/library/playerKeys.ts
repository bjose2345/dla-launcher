import { useEffect, useMemo, useRef, type PointerEvent as ReactPointerEvent } from "react";

import { useBoundKeys, useKeyBindings } from "../../preferences/KeyBindingsProvider";
import {
  eventCombo,
  insideModalDialog,
  isInteractiveTarget,
  matchBinding,
  type PlayerKeyAction,
  type PlayerScope,
} from "../../preferences/keyBindings";
import { PLAYER_SKIP_SECONDS, VOLUME_STEP } from "./audioPlayer";
import { PLAYBACK_RATES } from "./MediaDockMenu";
import type { MediaPlaybackValue } from "./MediaPlaybackProvider";
import { nextRepeat } from "./mediaSession";

export type PlayerKeyHandlers = Partial<Record<PlayerKeyAction, () => void>>;

/** What a held key goes on doing; every other key acts once per press. */
const REPEATING: ReadonlySet<PlayerKeyAction> = new Set(["SkipBack", "SkipForward", "VolumeUp", "VolumeDown"]);

/**
 * The player's keys, the same for audio and video (ADR 0128). The digits seek
 * to tenths of the length and give way to a key the listener chose.
 */
export function usePlayerKeys(
  scope: PlayerScope,
  handlers: PlayerKeyHandlers,
  { enabled = true, onSeekTenth }: { enabled?: boolean; onSeekTenth: (tenth: number) => void },
): void {
  const { bindings } = useKeyBindings();
  const bound = useMemo(() => Object.fromEntries(
    (Object.entries(handlers) as Array<[PlayerKeyAction, (() => void) | undefined]>).map(([action, run]) => [
      `${scope}${action}`,
      run && ((event: KeyboardEvent) => {
        if (!event.repeat || REPEATING.has(action)) run();
      }),
    ]),
  ), [handlers, scope]);
  useBoundKeys(scope, bound, { enabled });

  const onSeekTenthRef = useRef(onSeekTenth);
  onSeekTenthRef.current = onSeekTenth;
  useEffect(() => {
    if (!enabled) return undefined;
    const onKeyDown = (event: KeyboardEvent) => {
      if (!/^[0-9]$/.test(event.key) || event.ctrlKey || event.altKey || event.metaKey) return;
      if (event.defaultPrevented || isInteractiveTarget(event.target) || insideModalDialog(event.target)) return;
      const combo = eventCombo(event);
      if (combo && ([scope, "playback", "global"] as const).some((live) => matchBinding(bindings, live, combo))) return;
      event.preventDefault();
      onSeekTenthRef.current(Number(event.key));
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [bindings, enabled, scope]);
}

/** What the player bar's own controls do, by key. */
export function usePlaybackKeyHandlers(player: () => MediaPlaybackValue): PlayerKeyHandlers {
  return useMemo(() => {
    const changeSpeed = (direction: -1 | 1) => {
      const { playbackRate, setPlaybackRate } = player();
      const next = nextPlaybackRate(playbackRate, direction);
      if (next !== undefined) setPlaybackRate(next);
    };
    return {
      PlayPause: () => player().toggle(),
      SkipBack: () => player().skip(-PLAYER_SKIP_SECONDS),
      SkipForward: () => player().skip(PLAYER_SKIP_SECONDS),
      VolumeUp: () => player().setVolume(player().volume + VOLUME_STEP),
      VolumeDown: () => player().setVolume(player().volume - VOLUME_STEP),
      Mute: () => player().toggleMute(),
      Next: () => player().step(1),
      Previous: () => player().step(-1),
      Shuffle: () => {
        const { items, session, setShuffle } = player();
        if (session && items.length > 1) setShuffle(!session.shuffle);
      },
      Repeat: () => {
        const { session, setRepeatMode } = player();
        if (session) setRepeatMode(nextRepeat(session.repeatMode));
      },
      Faster: () => changeSpeed(1),
      Slower: () => changeSpeed(-1),
      NormalSpeed: () => player().setPlaybackRate(1),
    };
  }, [player]);
}

/** Seeks what plays to a tenth of its length. */
export function seekToTenth(playback: MediaPlaybackValue, tenth: number): void {
  if (playback.durationSeconds) playback.seek((tenth / 10) * playback.durationSeconds);
}

function nextPlaybackRate(rate: number, direction: -1 | 1): number | undefined {
  return direction === 1
    ? PLAYBACK_RATES.find((candidate) => candidate > rate)
    : PLAYBACK_RATES.filter((candidate) => candidate < rate).at(-1);
}

const PRESSED_CONTROL = "button, a[href], input[type='range'], input[type='checkbox'], [role='slider'], [role='treeitem']";

/**
 * For `onPointerDownCapture`: a control pressed with the pointer gives the
 * focus back on release, or it would keep the player's keys to itself. One
 * reached with Tab keeps the focus and its own keys.
 */
export function giveBackKeys(event: ReactPointerEvent): void {
  const control = event.target instanceof Element ? event.target.closest<HTMLElement>(PRESSED_CONTROL) : null;
  if (!control || insideModalDialog(control)) return;
  const release = () => {
    window.removeEventListener("pointerup", release, true);
    window.removeEventListener("pointercancel", release, true);
    // After the click, which may move the focus to the row the control is in.
    window.setTimeout(() => {
      const focused = document.activeElement;
      if (focused instanceof HTMLElement && focused.matches(PRESSED_CONTROL) && focused.contains(control)) focused.blur();
    });
  };
  window.addEventListener("pointerup", release, true);
  window.addEventListener("pointercancel", release, true);
}
