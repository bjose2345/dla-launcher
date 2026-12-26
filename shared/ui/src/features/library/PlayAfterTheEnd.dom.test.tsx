// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { KeyBindingsProvider } from "../../preferences/KeyBindingsProvider";
import { PresentationProvider } from "../../preferences/PresentationProvider";
import { fakeMediaSessions, playTo, playToTheEnd } from "../../test/fakeMediaSessions";
import { PATIENCE_MS } from "../../test/patience";
import { AudioPlayerStateProvider } from "./AudioPlayerState";
import { MediaDock } from "./MediaDock";
import { MediaPlaybackProvider, useMediaPlayback } from "./MediaPlaybackProvider";
import { orderedSessionItems } from "./mediaSession";
import { MediaSessionPage } from "./MediaSessionPage";
import type { MiniPlayerHost } from "./miniPlayer";
import { MiniPlayerProvider } from "./MiniPlayerProvider";
import { ReaderProvider } from "./ReaderProvider";
import type { LibraryGateway, MediaRepeatMode, MediaSession, MediaSessionItem, NativeVideoState } from "./types";

beforeEach(() => {
  vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue();
  vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => undefined);
  vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => undefined);
  vi.stubGlobal("fetch", vi.fn().mockResolvedValue({
    ok: true,
    status: 200,
    blob: vi.fn().mockResolvedValue(new Blob(["media"])),
  }));
  vi.stubGlobal("URL", { ...URL, createObjectURL: vi.fn(() => "blob:media"), revokeObjectURL: vi.fn() });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  window.localStorage.clear();
});

describe("a video played again after its end", () => {
  it("goes on in an open session, with its place saved and no notice", async () => {
    const { sessions, video, view } = await openVideo();
    await playToTheEnd(video());
    await waitFor(() => expect(sessions.latest().status).toBe("completed"));

    await playTo(video(), 7);
    fireEvent.pause(video());

    await waitFor(() => expect(sessions.latest()).toMatchObject({
      id: "session-2",
      status: "paused",
      progress: { positionMs: 7_000, completed: false },
    }));
    expect(sessions.refused).toEqual([]);
    expect(view.container.querySelector(".video-player-save-error")).toBeNull();
  });

  it("stays watched when nothing is played after the end, whatever is changed or closed", async () => {
    const { sessions, video, onBack } = await openVideo();
    await playToTheEnd(video());
    await waitFor(() => expect(sessions.latest().status).toBe("completed"));

    await act(async () => playback!.setRepeatMode("one"));
    await waitFor(() => expect(sessions.latest()).toMatchObject({ status: "completed", repeatMode: "one" }));
    fireEvent.click(leaveButton());

    await waitFor(() => expect(onBack).toHaveBeenCalledOnce());
    expect(sessions.latest().status).toBe("completed");
    expect(sessions.refused).toEqual([]);
  });

  it("goes on with a video picked from the list after the last one", async () => {
    const { sessions, video } = await openVideo({ items: 2, ordinal: 1 });
    await playToTheEnd(video());
    await waitFor(() => expect(sessions.latest().status).toBe("completed"));

    await act(async () => playback!.selectOrdinal(0));

    await waitFor(() => expect(sessions.latest()).toMatchObject({
      id: "session-2",
      status: "active",
      progress: { itemOrdinal: 0 },
    }));
    expect(sessions.refused).toEqual([]);
  });

  it("starts over in the same session with Repeat all", async () => {
    const { sessions, video } = await openVideo({ items: 2, ordinal: 1, repeatMode: "all" });
    await playToTheEnd(video());

    await waitFor(() => expect(sessions.latest()).toMatchObject({
      id: "session-1",
      status: "active",
      progress: { itemOrdinal: 0 },
    }));
    expect(sessions.refused).toEqual([]);
  });
});

describe.each(["page", "native"] as const)("shuffle and repeat from a video's bar, drawn by the %s", (surface) => {
  const native = surface === "native";
  const press = (name: string) => act(async () => {
    fireEvent.click(await screen.findByRole("button", { name }, { timeout: PATIENCE_MS }));
  });
  const at = (sessions: Sessions, ordinal: number) => waitFor(
    () => expect(sessions.latest().progress.itemOrdinal).toBe(ordinal),
    { timeout: PATIENCE_MS },
  );

  it("steps and goes on in the shuffled order, and back in the list's once it is off", async () => {
    const { sessions, end } = await openVideo({ items: 4, native });
    const order = orderedSessionItems(sessions.latest(), true).map(({ ordinal }) => ordinal);
    expect(order).not.toEqual([0, 1, 2, 3]);
    const from = order.indexOf(0);

    await press("Shuffle");
    await waitFor(() => expect(sessions.latest().shuffle).toBe(true), { timeout: PATIENCE_MS });
    for (const next of order.slice(from + 1)) {
      await press("Next");
      await at(sessions, next);
    }
    const nextButton = screen.getByRole<HTMLButtonElement>("button", { name: "Next" });
    expect(nextButton.disabled).toBe(true);
    for (const previous of order.slice(0, -1).reverse()) {
      await press("Previous");
      await at(sessions, previous);
    }
    await end();
    await at(sessions, order[1]!);

    const here = order[1]!;
    await press("Shuffle");
    await waitFor(() => expect(sessions.latest().shuffle).toBe(false), { timeout: PATIENCE_MS });
    await press(here < 3 ? "Next" : "Previous");
    await at(sessions, here < 3 ? here + 1 : here - 1);
    expect(sessions.refused).toEqual([]);
  });

  it("ends with the last of the shuffled order", async () => {
    const { sessions, end } = await openVideo({ items: 4, native });
    const order = orderedSessionItems(sessions.latest(), true).map(({ ordinal }) => ordinal);
    await press("Shuffle");
    await waitFor(() => expect(sessions.latest().shuffle).toBe(true), { timeout: PATIENCE_MS });
    await act(async () => playback!.selectOrdinal(order.at(-1)!));
    await at(sessions, order.at(-1)!);

    await end();

    await waitFor(() => expect(sessions.latest().status).toBe("completed"), { timeout: PATIENCE_MS });
    expect(sessions.latest().progress.itemOrdinal).toBe(order.at(-1));
  });

  it("goes round with Repeat all and plays one video again and again with Repeat one", async () => {
    const { sessions, control, video, end } = await openVideo({ items: 2, ordinal: 1, native });

    await press("Repeat off");
    await waitFor(() => expect(sessions.latest().repeatMode).toBe("all"), { timeout: PATIENCE_MS });
    await end();
    await at(sessions, 0);

    await press("Repeat all");
    await waitFor(() => expect(sessions.latest().repeatMode).toBe("one"), { timeout: PATIENCE_MS });
    if (!native) {
      expect(video().loop).toBe(true);
      return;
    }
    control.mockClear();
    await end();
    await waitFor(() => expect(control.mock.calls.map(([request]) => request)).toEqual([
      expect.objectContaining({ command: "seek", value: 0 }),
      expect.objectContaining({ command: "play" }),
    ]), { timeout: PATIENCE_MS });
    expect(sessions.latest()).toMatchObject({ status: "active", progress: { itemOrdinal: 0 } });
  });
});

describe("leaving a player whose session is gone", () => {
  const gone = {
    "ended by the last video": async (sessions: Sessions, video: () => HTMLVideoElement) => {
      await playToTheEnd(video());
      await waitFor(() => expect(sessions.latest().status).toBe("completed"));
      await playTo(video(), 2);
    },
    "closed elsewhere": async (sessions: Sessions) => sessions.endOutside(),
    "missing": async (sessions: Sessions) => {
      sessions.forget();
      sessions.gateway.openMediaSession.mockRejectedValue("installation not found");
    },
  };
  const ways = {
    "the back arrow": () => fireEvent.click(leaveButton()),
    "the bar's close button": () => fireEvent.click(screen.getByRole("button", { name: "Close player" })),
    "another work opened over it": () => void playback!.openWork("installation-2"),
  };

  for (const [state, lose] of Object.entries(gone)) {
    for (const [way, leave] of Object.entries(ways)) {
      it(`leaves a video by ${way} when its session is ${state}`, async () => {
        const { sessions, video, onBack } = await openVideo();
        await lose(sessions, video);

        await act(async () => leave());

        await waitFor(() => expect(onBack).toHaveBeenCalledOnce());
      });
    }
  }

  it("leaves a video although nothing answers any more", async () => {
    const { sessions, onBack } = await openVideo();
    sessions.gateway.updateMediaProgress.mockReturnValue(new Promise(() => {}));
    vi.useFakeTimers();
    try {
      fireEvent.click(leaveButton());
      await act(() => vi.advanceTimersByTimeAsync(2_500));
    } finally {
      vi.useRealTimers();
    }

    expect(onBack).toHaveBeenCalledOnce();
  });

  it("closes the audio player and opens the work again when its session is gone", async () => {
    const { sessions, audio } = await openAudio();
    sessions.endOutside();
    await act(async () => playback!.close());

    expect(playback!.session).toBeNull();
    await act(async () => void await playback!.openWork("installation-1"));
    await playTo(audio(), 4);
    await waitFor(() => expect(sessions.latest()).toMatchObject({ status: "active", progress: { positionMs: 4_000 } }));
    expect(sessions.refused).toEqual([]);
  });

  it("goes on saving when the session was closed elsewhere while audio plays", async () => {
    const { sessions, audio } = await openAudio();
    sessions.endOutside();
    await playTo(audio(), 9);

    await waitFor(() => expect(sessions.latest()).toMatchObject({
      id: "session-2",
      status: "active",
      progress: { positionMs: 9_000 },
    }));
  });
});

for (const kind of ["work", "personalized_voice"] as const) {
  describe(`audio of a ${kind} session played again after its end`, () => {
    it("keeps the session open, and the place saved, when a track ends and the next one starts", async () => {
      const { sessions, audio } = await openAudio({ kind });
      await playToTheEnd(audio());
      await waitFor(() => expect(playback!.item?.ordinal).toBe(1));
      await playTo(audio(), 5);

      await waitFor(() => expect(sessions.latest()).toMatchObject({
        id: "session-1",
        status: "active",
        progress: { itemOrdinal: 1, positionMs: 5_000 },
      }));
      expect(sessions.refused).toEqual([]);
    });

    it("plays the last track again in an open session", async () => {
      const { sessions, audio } = await openAudio({ kind, ordinal: 1 });
      await playToTheEnd(audio());
      await waitFor(() => expect(sessions.latest().status).toBe("completed"));

      await act(async () => playback!.toggle());
      await playTo(audio(), 3);

      await waitFor(() => expect(sessions.latest()).toMatchObject({
        id: "session-2",
        status: "active",
        progress: { itemOrdinal: 1, positionMs: 3_000 },
      }));
      expect(playback!.session?.id).toBe("session-1");
      expect(sessions.refused).toEqual([]);

      await act(async () => playback!.close());
      await waitFor(() => expect(sessions.latest().status).toBe("closed"));
    });

    it("plays a track picked after the end in an open session", async () => {
      const { sessions, audio } = await openAudio({ kind, ordinal: 1 });
      await playToTheEnd(audio());
      await waitFor(() => expect(sessions.latest().status).toBe("completed"));

      await act(async () => playback!.selectOrdinal(0));
      await playTo(audio(), 3);

      await waitFor(() => expect(sessions.latest()).toMatchObject({
        id: "session-2",
        progress: { itemOrdinal: 0, positionMs: 3_000 },
      }));
      expect(sessions.refused).toEqual([]);
    });
  });
}

describe("audio repeat modes at the end", () => {
  it.each([
    ["one", 2, 1, 1],
    ["all", 2, 1, 0],
    ["all", 1, 0, 0],
  ] as const)("goes on in the same session with Repeat %s and %i tracks", async (repeatMode, items, ordinal, next) => {
    const { sessions, audio } = await openAudio({ repeatMode, items, ordinal });
    await playToTheEnd(audio());
    await waitFor(() => expect(playback!.item?.ordinal).toBe(next));
    await playTo(audio(), 2);

    await waitFor(() => expect(sessions.latest()).toMatchObject({
      id: "session-1",
      status: "active",
      progress: { itemOrdinal: next, positionMs: 2_000 },
    }));
    expect(sessions.refused).toEqual([]);
  });

  it("takes a repeat mode chosen after the end and stays finished", async () => {
    const { sessions, audio } = await openAudio({ ordinal: 1 });
    await playToTheEnd(audio());
    await waitFor(() => expect(sessions.latest().status).toBe("completed"));

    await act(async () => playback!.setRepeatMode("all"));

    await waitFor(() => expect(playback!.session?.repeatMode).toBe("all"));
    expect(sessions.latest()).toMatchObject({ status: "completed", repeatMode: "all" });
    expect(sessions.refused).toEqual([]);
  });
});

describe.each(["audio", "video", "native video"] as const)("Next and Previous at the ends of a list of %s", (kind) => {
  const open = (opened: Opened) => (
    kind === "audio" ? openAudio(opened) : openVideo({ ...opened, native: kind === "native video" })
  );
  const button = (name: string) => screen.getByRole<HTMLButtonElement>("button", { name });
  const at = (ordinal: number) => waitFor(
    () => expect(playback!.item?.ordinal).toBe(ordinal),
    { timeout: PATIENCE_MS },
  );

  it("go round with Repeat all, from the bar and from the keys", async () => {
    const { sessions } = await open({ items: 3, ordinal: 2, repeatMode: "all" });

    fireEvent.click(button("Next"));
    await at(0);
    expect(button("Previous").disabled).toBe(false);
    fireEvent.click(button("Previous"));
    await at(2);
    fireEvent.keyDown(document.body, { key: "ArrowRight", code: "ArrowRight", ctrlKey: true });
    await at(0);
    fireEvent.keyDown(document.body, { key: "ArrowLeft", code: "ArrowLeft", ctrlKey: true });
    await at(2);
    expect(sessions.refused).toEqual([]);
  });

  it("go round in the same shuffled order", async () => {
    const { sessions } = await open({ items: 4, repeatMode: "all" });
    const order = orderedSessionItems(sessions.latest(), true).map(({ ordinal }) => ordinal);
    fireEvent.click(button("Shuffle"));
    await waitFor(() => expect(sessions.latest().shuffle).toBe(true), { timeout: PATIENCE_MS });
    await act(async () => playback!.selectOrdinal(order.at(-1)!));
    await at(order.at(-1)!);

    for (const next of [...order, order[0]!]) {
      fireEvent.click(button("Next"));
      await at(next);
    }
    fireEvent.click(button("Previous"));
    await at(order.at(-1)!);
  });

  it.each(["off", "one"] as const)("stay at the ends with Repeat %s", async (repeatMode) => {
    await open({ items: 2, ordinal: 1, repeatMode });
    expect(button("Next").disabled).toBe(true);

    fireEvent.click(button("Previous"));
    await at(0);
    expect(button("Previous").disabled).toBe(true);
    expect(button("Next").disabled).toBe(false);
  });
});

describe("the end-of-track timer with Repeat all", () => {
  it("stops on the last track, which stays finished", async () => {
    const { sessions, audio } = await openAudio({ ordinal: 1, repeatMode: "all" });
    act(() => playback!.soundRoom.setSleepTimer("endOfTrack"));
    await playToTheEnd(audio());

    await waitFor(() => expect(sessions.latest().status).toBe("completed"), { timeout: PATIENCE_MS });
    expect(playback!.item?.ordinal).toBe(1);
    expect(playback!.playing).toBe(false);
  });
});

describe("the mini player after the end", () => {
  it("plays again in an open session", async () => {
    let send: ((event: unknown) => void) | null = null;
    const host = {
      readMiniPlayer: vi.fn(async () => ({ available: true, running: false })),
      showMiniPlayer: vi.fn(async () => ({ available: true, running: true })),
      hideMiniPlayer: vi.fn(async () => undefined),
      sendMiniPlayerTrack: vi.fn(async () => undefined),
      sendMiniPlayer: vi.fn(),
      watchMinimized: vi.fn(),
      subscribeMiniPlayer: vi.fn((next: (event: unknown) => void) => {
        send = next;
        return () => undefined;
      }),
    } satisfies MiniPlayerHost;
    const { sessions, audio } = await openAudio({ ordinal: 1, host });
    fireEvent.click(await screen.findByRole("button", { name: "Mini player" }));
    await waitFor(() => expect(host.showMiniPlayer).toHaveBeenCalled());
    await playToTheEnd(audio());
    await waitFor(() => expect(sessions.latest().status).toBe("completed"));
    vi.mocked(HTMLMediaElement.prototype.play).mockClear();

    await act(async () => send!({ kind: "command", name: "playPause" }));
    await waitFor(() => expect(HTMLMediaElement.prototype.play).toHaveBeenCalled());
    await playTo(audio(), 3);

    await waitFor(() => expect(sessions.latest()).toMatchObject({
      id: "session-2",
      status: "active",
      progress: { itemOrdinal: 1, positionMs: 3_000 },
    }));
    expect(sessions.refused).toEqual([]);

    await act(async () => playback!.setRepeatMode("all"));
    await waitFor(() => expect(playback!.session?.repeatMode).toBe("all"), { timeout: PATIENCE_MS });
    await act(async () => send!({ kind: "command", name: "next" }));
    await waitFor(() => expect(playback!.item?.ordinal).toBe(0), { timeout: PATIENCE_MS });
    await act(async () => send!({ kind: "command", name: "previous" }));
    await waitFor(() => expect(playback!.item?.ordinal).toBe(1), { timeout: PATIENCE_MS });
  });
});

type Sessions = ReturnType<typeof fakeMediaSessions>;

let playback: ReturnType<typeof useMediaPlayback> | null = null;

function ReadPlayback() {
  playback = useMediaPlayback();
  return null;
}

interface Opened {
  action?: "play_audio" | "play_video";
  kind?: MediaSession["kind"];
  items?: number;
  ordinal?: number;
  repeatMode?: MediaRepeatMode;
  host?: MiniPlayerHost;
  /** The video plays in a window of its own, as on Windows. */
  native?: boolean;
}

function leaveButton() {
  return screen.getByRole("button", { name: "Back to Library" });
}

async function openVideo(opened: Opened = {}) {
  const sessions = fakeMediaSessions(session({ items: 1, ...opened, action: "play_video" }));
  const surface: { listener?: (state: NativeVideoState) => void; request?: { ordinal: number } } = {};
  const control = vi.fn().mockResolvedValue(undefined);
  const gateway = {
    ...libraryGateway(sessions),
    ...(opened.native ? {
      openNativeVideo: vi.fn(async (request: { ordinal: number }) => {
        surface.request = request;
        return { surfaceId: `surface-${request.ordinal}`, subtitles: [] };
      }),
      updateNativeVideoViewport: vi.fn().mockResolvedValue(undefined),
      controlNativeVideo: control,
      closeNativeVideo: vi.fn().mockResolvedValue(undefined),
      subscribeNativeVideoState: vi.fn(async (listener: (state: NativeVideoState) => void) => {
        surface.listener = listener;
        return () => undefined;
      }),
    } : {}),
  } as LibraryGateway;
  const onBack = vi.fn();
  const view = render(
    <Providers gateway={gateway}>
      <ReaderProvider gateway={gateway}>
        <MediaSessionPage installationId="installation-1" gateway={gateway} onBack={onBack} />
      </ReaderProvider>
    </Providers>,
  );
  const video = () => view.container.querySelector("video")!;
  if (opened.native) {
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(new DOMRectReadOnly(0, 0, 640, 360) as DOMRect);
  }
  const end = async () => {
    if (!opened.native) return playToTheEnd(video());
    const ordinal = sessions.latest().progress.itemOrdinal;
    await waitFor(() => expect(surface.request?.ordinal).toBe(ordinal), { timeout: PATIENCE_MS });
    await act(async () => surface.listener?.({
      surfaceId: `surface-${ordinal}`,
      sessionId: sessions.latest().id,
      ordinal,
      kind: "ended",
      positionSeconds: 60,
      durationSeconds: 60,
      paused: true,
      ended: true,
      readyState: 4,
      errorCode: null,
      subtitleTrack: null,
      actionOrdinal: null,
      fullscreen: false,
    }));
  };
  if (opened.native) {
    await waitFor(() => expect(surface.listener).toBeTypeOf("function"), { timeout: PATIENCE_MS });
  } else {
    await waitFor(() => expect(video()?.getAttribute("src")).toBeTruthy(), { timeout: PATIENCE_MS });
    await playTo(video(), 1);
  }
  return { sessions, onBack, video, view, control, end };
}

async function openAudio(opened: Opened = {}) {
  const sessions = fakeMediaSessions(session({ items: 2, ...opened, action: "play_audio" }));
  const gateway = libraryGateway(sessions);
  const view = render(<Providers gateway={gateway} host={opened.host}><p>Library</p></Providers>);
  const audio = () => view.container.querySelector("audio")!;
  await act(async () => {
    if (opened.kind === "personalized_voice") await playback!.openVoiceQueue();
    else await playback!.openWork("installation-1");
  });
  await waitFor(() => expect(audio().getAttribute("src")).toBeTruthy());
  await playTo(audio(), 1);
  return { sessions, audio, view };
}

function Providers({ gateway, host, children }: {
  gateway: LibraryGateway;
  host?: MiniPlayerHost | undefined;
  children: React.ReactNode;
}) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return (
    <QueryClientProvider client={client}>
      <PresentationProvider>
        <KeyBindingsProvider>
          <MediaPlaybackProvider gateway={gateway}>
            <AudioPlayerStateProvider gateway={gateway}>
              <MiniPlayerProvider host={host} gateway={gateway}>
                <ReadPlayback />
                {children}
                <MediaDock shownPlayer={null} onOpenPlayer={vi.fn()} />
              </MiniPlayerProvider>
            </AudioPlayerStateProvider>
          </MediaPlaybackProvider>
        </KeyBindingsProvider>
      </PresentationProvider>
    </QueryClientProvider>
  );
}

function libraryGateway(sessions: Sessions): LibraryGateway {
  return {
    ...sessions.gateway,
    readInstallation: vi.fn().mockResolvedValue({
      id: "installation-1",
      rootPath: "/library/made-up",
      platform: "linux",
      status: "ready",
      detection: { catalogIdentity: null, contentItems: [], launchCandidates: [] },
      overrides: { catalogIdentity: null, customTitle: "Made-up work", contentItems: [] },
    }),
    mediaAssetUrl: vi.fn((sessionId: string, ordinal: number) => `dla-media://localhost/${sessionId}/${ordinal}`),
    listInstallationImages: vi.fn().mockResolvedValue([]),
    readAudioSubtitles: vi.fn().mockResolvedValue({ tracks: [] }),
    readOwnWorkDetails: vi.fn().mockResolvedValue(null),
  } as unknown as LibraryGateway;
}

function session({ action = "play_audio", kind = "work", items = 1, ordinal = 0, repeatMode = "off" }: Opened): MediaSession {
  const item = (index: number): MediaSessionItem => ({
    ordinal: index,
    installationId: "installation-1",
    workCode: null,
    relativePath: `made-up-${index}.${action === "play_video" ? "mp4" : "mp3"}`,
    mediaType: action === "play_video" ? "video" : "audio",
    sizeBytes: 1024,
    discNumber: null,
    trackNumber: index + 1,
    bonus: false,
  });
  return {
    id: "session-1",
    kind,
    installationId: "installation-1",
    action,
    status: "active",
    repeatMode,
    shuffle: false,
    items: Array.from({ length: items }, (_, index) => item(index)),
    progress: { itemOrdinal: ordinal, positionMs: 0, durationMs: null, completed: false, updatedAt: "2026-12-21T00:00:00Z" },
    openedAt: "2026-12-21T00:00:00Z",
    updatedAt: "2026-12-21T00:00:00Z",
    endedAt: null,
    error: null,
  };
}
