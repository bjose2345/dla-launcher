import { createContext, useContext, useSyncExternalStore } from "react";

import { useOptionalPlaybackStore, type SoundRoomControls } from "./MediaPlaybackProvider";

/**
 * What the audio drawer reads of the player and asks of it. In the main
 * window that is the app's player; in the drawer's own window (ADR 0113) the
 * main window's player, through the messages between the two.
 */
export interface DrawerPlayback {
  playing: boolean;
  positionSeconds: number;
  durationSeconds: number | null;
  playbackRate: number;
  soundRoom: SoundRoomControls;
  selectOrdinal: (ordinal: number) => void;
}

const DrawerPlaybackContext = createContext<DrawerPlayback | null>(null);

export const DrawerPlaybackProvider = DrawerPlaybackContext.Provider;

const neverChanges = () => () => undefined;

/** One part of it, as `usePlaybackPart` has it: `pick` returns something kept by identity. */
export function useDrawerPlayback<Part>(pick: (playback: DrawerPlayback) => Part): Part {
  const relayed = useContext(DrawerPlaybackContext);
  const store = useOptionalPlaybackStore();
  const playback = () => relayed ?? store?.read();
  if (!playback()) throw new Error("useDrawerPlayback must be used within MediaPlaybackProvider or DrawerPlaybackProvider");
  return useSyncExternalStore(store?.subscribe ?? neverChanges, () => pick(playback()!));
}
