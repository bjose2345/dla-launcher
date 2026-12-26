import { act } from "@testing-library/react";
import { vi } from "vitest";

import type { MediaSession, UpdateMediaProgressRequest, UpdateMediaQueueSettingsRequest } from "../features/library/types";

const CLOSED = "media session is already closed";

/**
 * Media sessions with the rules of the launcher's own service: opening
 * answers with the open session or starts a new one, the last item's end
 * completes a session, and only a completed place is still taken after that.
 */
export function fakeMediaSessions(first: MediaSession) {
  const sessions: MediaSession[] = [];
  const refused: string[] = [];
  const isOpen = (session: MediaSession) => session.status === "active" || session.status === "paused";
  const read = (id: string) => {
    const session = sessions.find((candidate) => candidate.id === id);
    if (!session) throw `media session not found: ${id}`;
    return session;
  };
  const write = (session: MediaSession, change: Partial<MediaSession>) => {
    const updated = { ...session, ...change };
    sessions[sessions.indexOf(session)] = updated;
    return updated;
  };
  const refuse = (what: string): never => {
    refused.push(what);
    throw CLOSED;
  };
  const open = async () => {
    const open = sessions.find(isOpen);
    if (open) return open;
    const last = sessions.at(-1);
    const session: MediaSession = {
      ...first,
      id: sessions.length === 0 ? first.id : `session-${sessions.length + 1}`,
      status: "active",
      repeatMode: last?.repeatMode ?? first.repeatMode,
      shuffle: last?.shuffle ?? first.shuffle,
    };
    sessions.push(session);
    return session;
  };
  const gateway = {
    openMediaSession: vi.fn(open),
    openPersonalizedVoiceQueue: vi.fn(open),
    updateMediaProgress: vi.fn(async ({ sessionId, status, ...place }: UpdateMediaProgressRequest) => {
      const session = read(sessionId);
      if (!isOpen(session) && !(session.status === "completed" && status === "completed")) return refuse("progress");
      return write(session, { status, progress: { ...place, updatedAt: session.updatedAt } });
    }),
    updateMediaQueueSettings: vi.fn(async ({ sessionId, repeatMode, shuffle }: UpdateMediaQueueSettingsRequest) => {
      const session = read(sessionId);
      return isOpen(session) ? write(session, { repeatMode, shuffle }) : refuse("settings");
    }),
    closeMediaSession: vi.fn(async (id: string) => {
      const session = read(id);
      return isOpen(session) ? write(session, { status: "closed" }) : session;
    }),
  };
  return {
    gateway,
    refused,
    latest: () => sessions.at(-1)!,
    /** The session ends behind the player's back. */
    endOutside: () => {
      write(sessions.at(-1)!, { status: "closed" });
    },
    forget: () => {
      sessions.length = 0;
    },
  };
}

/** The element reaches `seconds` of a minute while it plays. */
export async function playTo(element: HTMLMediaElement, seconds: number) {
  const properties = { readyState: 4, duration: 60, currentTime: seconds, paused: false, ended: false };
  for (const [name, value] of Object.entries(properties)) {
    Object.defineProperty(element, name, { configurable: true, writable: true, value });
  }
  await act(async () => {
    element.dispatchEvent(new Event("loadedmetadata"));
    await Promise.resolve();
  });
  await act(async () => {
    element.currentTime = seconds;
    element.dispatchEvent(new Event("seeked"));
    element.dispatchEvent(new Event("play"));
    element.dispatchEvent(new Event("timeupdate"));
    await Promise.resolve();
  });
}

/** The element plays its last second out. */
export async function playToTheEnd(element: HTMLMediaElement) {
  await playTo(element, 60);
  Object.defineProperty(element, "paused", { configurable: true, writable: true, value: true });
  Object.defineProperty(element, "ended", { configurable: true, writable: true, value: true });
  await act(async () => {
    element.dispatchEvent(new Event("ended"));
    await Promise.resolve();
  });
}
