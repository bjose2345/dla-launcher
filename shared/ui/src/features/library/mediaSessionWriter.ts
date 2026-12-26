import type {
  LibraryGateway,
  MediaRepeatMode,
  MediaSession,
  MediaSessionItem,
  UpdateMediaProgressRequest,
} from "./types";

export type MediaSessionWriterGateway = Pick<
  LibraryGateway,
  | "openMediaSession"
  | "openPersonalizedVoiceQueue"
  | "closeMediaSession"
  | "updateMediaProgress"
  | "updateMediaQueueSettings"
>;

export type MediaPlace = Omit<UpdateMediaProgressRequest, "sessionId">;

/** Writes a player's place, in order, to the session that is open for what it plays. */
export interface MediaSessionWriter {
  /** The session in the shown one's terms, or null when there was nothing to write. */
  save(place: MediaPlace): Promise<MediaSession | null>;
  saveSettings(repeatMode: MediaRepeatMode, shuffle: boolean): Promise<void>;
  /** The shown session's tracks from now on. */
  changeItems(items: MediaSessionItem[]): void;
  /**
   * Saves the last place and opens the session that takes over, after which
   * this one writes nothing more; null when that is the session it has.
   */
  handOver(place: MediaPlace, open: () => Promise<MediaSession>): Promise<MediaSession | null>;
  /** Saves the last place of a work that another takes over from. Its session stays open; never fails. */
  leave(place: MediaPlace): Promise<void>;
  /** Saves the last place and ends the session. Never fails: a session already gone is closed. */
  close(place?: MediaPlace): Promise<void>;
}

const LAST_PLACE_MS = 500;
const LEAVE_WITHIN_MS = 2_000;

/**
 * The last item's end completes a session and closes it for good (ADR 0024),
 * while the player stays on it. What is played after that belongs to the next
 * session, opened by the first place away from the end; the player keeps
 * showing the session it opened with, whose files are still served.
 */
export function createMediaSessionWriter(
  gateway: MediaSessionWriterGateway,
  opened: MediaSession,
): MediaSessionWriter {
  let shown = opened;
  let target = shown;
  let ended: MediaPlace | null = null;
  let written: MediaPlace | null = null;
  let closed = false;
  let handedOver = false;
  let queue: Promise<unknown> = Promise.resolve();

  const enqueue = <T>(run: () => Promise<T>): Promise<T> => {
    const operation = queue.then(run);
    queue = operation.catch(() => undefined);
    return operation;
  };

  const openNext = () => shown.kind === "personalized_voice"
    ? gateway.openPersonalizedVoiceQueue()
    : gateway.openMediaSession(shown.installationId);

  // Another way out may have closed the session meanwhile. Opening answers
  // with the same session while it is open, so a new one tells the two apart.
  const send = async <T>(run: (session: MediaSession) => Promise<T>): Promise<T> => {
    const refused = target;
    try {
      return await run(refused);
    } catch (error) {
      const next = await openNext().catch(() => null);
      if (!next || next.id === refused.id) throw error;
      target = next;
      return run(next);
    }
  };

  const put = async (place: MediaPlace): Promise<MediaSession | null> => {
    const updated = await send(async (session) => {
      const ordinal = ordinalIn(shown, place.itemOrdinal, session);
      return ordinal === null
        ? null
        : gateway.updateMediaProgress({ sessionId: session.id, ...place, itemOrdinal: ordinal });
    });
    ended = place.completed ? place : null;
    written = place;
    return updated && inTermsOf(shown, updated, place.itemOrdinal);
  };

  const save = async (place: MediaPlace): Promise<MediaSession | null> => {
    if (ended && !place.completed) {
      if (isAtEnd(place, ended)) return null;
      target = await openNext();
      ended = null;
    }
    return put(place);
  };

  const saveLast = async (place: MediaPlace): Promise<void> => {
    if (closed || handedOver) return;
    if (written?.itemOrdinal === place.itemOrdinal && written.positionMs === place.positionMs) return;
    await save(place).catch(() => undefined);
  };

  return {
    save: (place) => enqueue(async () => (closed || handedOver ? null : save(place))),
    handOver: (place, open) => enqueue(async () => {
      if (closed || handedOver) return null;
      await save(place).catch(() => undefined);
      const next = await open();
      if (next.id === target.id) return null;
      target = next;
      handedOver = true;
      return next;
    }),
    saveSettings: (repeatMode, shuffle) => enqueue(async () => {
      if (handedOver) return;
      const finished = ended;
      if (finished) {
        target = await openNext();
        ended = null;
      }
      await send((session) => (
        gateway.updateMediaQueueSettings({ sessionId: session.id, repeatMode, shuffle })
      ));
      // A choice made after the end does not make a finished work unfinished.
      if (finished) await put(finished);
    }),
    changeItems: (items) => {
      shown = { ...shown, items };
    },
    leave: (place) => within(enqueue(() => saveLast(place)), LEAVE_WITHIN_MS),
    close: (place) => {
      const closing = enqueue(async () => {
        if (closed) return;
        if (place) await saveLast(place);
        closed = true;
        await gateway.closeMediaSession(target.id);
      }).catch(() => undefined);
      return within(closing, LEAVE_WITHIN_MS);
    },
  };
}

function isAtEnd(place: MediaPlace, ended: MediaPlace): boolean {
  return place.itemOrdinal === ended.itemOrdinal
    && place.positionMs >= ended.positionMs - Math.min(LAST_PLACE_MS, ended.positionMs / 2);
}

function ordinalIn(shown: MediaSession, ordinal: number, session: MediaSession): number | null {
  if (session.id === shown.id) return ordinal;
  const item = shown.items.find((candidate) => candidate.ordinal === ordinal);
  return session.items.find((candidate) => (
    candidate.installationId === item?.installationId
    && candidate.relativePath === item.relativePath
  ))?.ordinal ?? null;
}

function inTermsOf(shown: MediaSession, updated: MediaSession, itemOrdinal: number): MediaSession {
  if (updated.id === shown.id) return updated;
  return {
    ...updated,
    id: shown.id,
    items: shown.items,
    progress: { ...updated.progress, itemOrdinal },
  };
}

async function within(operation: Promise<void>, limitMs: number): Promise<void> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  await Promise.race([
    operation,
    new Promise<void>((resolve) => {
      timer = setTimeout(resolve, limitMs);
    }),
  ]);
  clearTimeout(timer);
}
