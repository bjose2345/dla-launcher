// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { Profiler, type ReactElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { Notice } from "../../app/Notice";
import { KeyBindingsProvider } from "../../preferences/KeyBindingsProvider";
import { PresentationProvider } from "../../preferences/PresentationProvider";
import { PATIENCE_MS } from "../../test/patience";
import { MediaDock } from "./MediaDock";
import { MediaPlaybackProvider, useMediaPlayback } from "./MediaPlaybackProvider";
import type { LibraryGateway, MediaSession, MediaSessionItem, NativeVideoState } from "./types";
import { VideoPlayer } from "./VideoPlayer";

beforeEach(() => {
  vi.stubGlobal("fetch", vi.fn().mockResolvedValue({ ok: true, status: 200 }));
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => (
    window.setTimeout(() => callback(0), 0)
  ));
  vi.stubGlobal("cancelAnimationFrame", (handle: number) => window.clearTimeout(handle));
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
    x: 10, y: 96, left: 10, top: 96, width: 640, height: 360, right: 650, bottom: 456, toJSON: () => ({}),
  });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("VideoPlayer with a surface the page draws the bar for", () => {
  it("shows its own bar beside a native surface that nothing can be drawn over", async () => {
    const { gateway } = renderPlayer();

    await waitFor(() => expect(gateway.openNativeVideo).toHaveBeenCalledOnce());
    expect(screen.getByRole("button", { name: "Back to Library" })).toBeTruthy();
    expect(document.querySelector(".video-player-page")?.classList.contains("is-page-chrome")).toBe(true);
  });

  it("settles instead of republishing its controls for a page that passes new callbacks on every render", async () => {
    let renders = 0;
    const { gateway } = renderPlayer({
      wrap: (player) => function Page() {
        // Like MediaSessionPage: reads the playback context and passes
        // inline callbacks.
        useMediaPlayback();
        renders += 1;
        // act() would wait for a loop without end.
        if (renders > 100) throw new Error("The page renders without end");
        return player({ onRepeatMode: () => {}, onShuffle: () => {}, onBack: () => {} });
      },
    });
    await waitFor(() => expect(gateway.openNativeVideo).toHaveBeenCalledOnce());
    const rest = async () => {
      for (let turn = 0; turn < 10; turn += 1) await act(async () => undefined);
    };
    await rest();
    const settled = renders;
    await rest();

    expect(renders).toBe(settled);
    expect(settled).toBeLessThan(20);
  });

  it("keeps the chosen position until the native player reports a seek near it", async () => {
    let playback: ReturnType<typeof useMediaPlayback> | undefined;
    const { gateway, events } = renderPlayer({
      wrap: (player) => function Page() {
        playback = useMediaPlayback();
        return player({});
      },
    });
    await waitFor(() => expect(events.listener).toBeTypeOf("function"));
    act(() => events.listener?.({ ...nativeState("ready"), durationSeconds: 100, readyState: 4 }));

    act(() => playback?.seek(40));
    expect(gateway.controlNativeVideo).toHaveBeenCalledWith({ sessionId: "session-1", command: "seek", value: 40 });
    expect(playback?.positionSeconds).toBe(40);

    act(() => events.listener?.({ ...nativeState("time"), durationSeconds: 100, positionSeconds: 12.5, readyState: 4 }));
    expect(playback?.positionSeconds).toBe(40);
    act(() => events.listener?.({ ...nativeState("time"), durationSeconds: 100, positionSeconds: 0, readyState: 4 }));
    expect(playback?.positionSeconds).toBe(40);

    act(() => events.listener?.({ ...nativeState("time"), durationSeconds: 100, positionSeconds: 39.8, readyState: 4 }));
    expect(playback?.positionSeconds).toBe(39.8);
    act(() => events.listener?.({ ...nativeState("time"), durationSeconds: 100, positionSeconds: 40.3, readyState: 4 }));
    expect(playback?.positionSeconds).toBe(40.3);
  });

  it("scrubs with preview seeks and holds the thumb until the accurate seek on release lands", async () => {
    let playback: ReturnType<typeof useMediaPlayback> | undefined;
    const { gateway, events } = renderPlayer({
      wrap: (player) => function Page() {
        playback = useMediaPlayback();
        return player({});
      },
    });
    await waitFor(() => expect(events.listener).toBeTypeOf("function"));
    act(() => events.listener?.({ ...nativeState("ready"), durationSeconds: 100, readyState: 4 }));
    gateway.controlNativeVideo.mockClear();

    act(() => playback?.seek(30, false));
    act(() => playback?.seek(31, false));
    expect(gateway.controlNativeVideo.mock.calls.map(([request]) => request)).toEqual([
      { sessionId: "session-1", command: "seek", value: 30, preview: true },
      { sessionId: "session-1", command: "seek", value: 31, preview: true },
    ]);
    // A preview seek lands on a keyframe near the thumb; the thumb stays put.
    act(() => events.listener?.({ ...nativeState("time"), durationSeconds: 100, positionSeconds: 30.9, readyState: 4 }));
    expect(playback?.positionSeconds).toBe(31);

    act(() => playback?.seek(31));
    expect(gateway.controlNativeVideo).toHaveBeenLastCalledWith({ sessionId: "session-1", command: "seek", value: 31 });
    act(() => events.listener?.({ ...nativeState("time"), durationSeconds: 100, positionSeconds: 31.1, readyState: 4 }));
    expect(playback?.positionSeconds).toBe(31.1);
  });

  it("renders once for each time the picture reports, not again for the bar it tells", async () => {
    const commits = vi.fn();
    const { events } = renderPlayer({
      dock: true,
      wrap: (player) => function Page() {
        return <Profiler id="player" onRender={commits}>{player({})}</Profiler>;
      },
    });
    await waitFor(() => expect(events.listener).toBeTypeOf("function"));
    act(() => events.listener?.({ ...nativeState("ready"), durationSeconds: 100, readyState: 4 }));
    commits.mockClear();

    for (const positionSeconds of [10, 11, 12]) {
      act(() => events.listener?.({ ...nativeState("time"), durationSeconds: 100, positionSeconds, readyState: 4 }));
    }

    expect(commits).toHaveBeenCalledTimes(3);
    expect(screen.getByRole<HTMLInputElement>("slider", { name: "Playback position" }).value).toBe("12");
  });

  it("plays and pauses from a click on the picture", async () => {
    const { gateway, events } = renderPlayer();
    await waitFor(() => expect(events.listener).toBeTypeOf("function"));
    act(() => events.listener?.({ ...nativeState("ready"), durationSeconds: 100, readyState: 4 }));
    const picture = document.querySelector(".video-player-native-surface") as HTMLElement;

    fireEvent.click(picture);
    await waitFor(() => expect(gateway.controlNativeVideo).toHaveBeenCalledWith({ sessionId: "session-1", command: "play", badge: true }));

    act(() => events.listener?.({ ...nativeState("playing"), durationSeconds: 100, readyState: 4, paused: false }));
    fireEvent.click(picture);
    expect(gateway.controlNativeVideo).toHaveBeenCalledWith({ sessionId: "session-1", command: "pause", badge: true });
    // The native picture draws the badge itself.
    expect(document.querySelector(".video-player-badge")).toBeNull();
  });

  it("shows the audio page's arrow in fullscreen and tells the surface what lies over it", async () => {
    const { gateway, events } = renderPlayer();
    await waitFor(() => expect(events.listener).toBeTypeOf("function"));
    act(() => events.listener?.({ ...nativeState("fullscreen"), fullscreen: true, readyState: 4 }));

    const exit = await screen.findByRole("button", { name: "Exit full screen" });
    expect(exit.classList.contains("app-back-button")).toBe(true);
    expect(screen.queryByRole("button", { name: "Back to Library" })).toBeNull();
    await waitFor(() => {
      const last = gateway.updateNativeVideoViewport.mock.calls.at(-1);
      expect(last?.[3]).toEqual(expect.arrayContaining([expect.objectContaining({ width: 640, height: 360 })]));
    });

    fireEvent.click(exit);
    expect(gateway.controlNativeVideo).toHaveBeenCalledWith({ sessionId: "session-1", command: "fullscreen", enabled: false });
  });

  const place = (x: number, y: number, width: number, height: number) => ({
    x, y, left: x, top: y, width, height, right: x + width, bottom: y + height, toJSON: () => ({}),
  });
  const placeTheBar = () => vi.mocked(HTMLElement.prototype.getBoundingClientRect)
    .mockImplementation(function measure(this: HTMLElement) {
      if (this.matches(".media-dock")) return place(160, 621, 960, 77);
      if (this.matches(".media-dock-menu-panel")) return place(700, 320, 256, 300);
      if (this.matches(".app-notice")) return place(882, 583, 380, 49);
      if (this.matches(".video-player-fullscreen-exit")) return place(16, 16, 40, 36);
      return place(0, 0, 1280, 720);
    });
  const reported = (gateway: ReturnType<typeof renderPlayer>["gateway"]) => (
    (gateway.updateNativeVideoViewport.mock.calls.at(-1)?.[3] as { x: number; y: number; width: number; height: number }[])
      .map(({ x, y, width, height }) => [x, y, width, height])
  );

  it("cuts the bar's own rectangle and its open menu out of the surface in full screen", async () => {
    placeTheBar();
    const { gateway, events } = renderPlayer({ dock: true });
    await waitFor(() => expect(events.listener).toBeTypeOf("function"), { timeout: PATIENCE_MS });
    act(() => events.listener?.({ ...nativeState("fullscreen"), fullscreen: true, readyState: 4 }));

    await waitFor(() => expect(reported(gateway)).toEqual([[16, 16, 40, 36], [160, 621, 960, 77]]), { timeout: PATIENCE_MS });
    fireEvent.click(screen.getByRole("button", { name: "More options" }));
    await waitFor(() => expect(reported(gateway)).toEqual([
      [16, 16, 40, 36], [160, 621, 960, 77], [700, 320, 256, 300],
    ]), { timeout: PATIENCE_MS });
  });

  it("cuts an open menu out of the surface outside full screen too, where only the menu lies over it", async () => {
    placeTheBar();
    const { gateway } = renderPlayer({ dock: true });
    await waitFor(() => expect(gateway.updateNativeVideoViewport).toHaveBeenCalled(), { timeout: PATIENCE_MS });
    expect(reported(gateway)).toEqual([]);

    fireEvent.click(screen.getByRole("button", { name: "More options" }));

    await waitFor(() => expect(reported(gateway)).toEqual([[700, 320, 256, 300]]), { timeout: PATIENCE_MS });
  });

  it("cuts a notice out of the surface outside full screen, and not in it, where the notice is hidden", async () => {
    placeTheBar();
    const { gateway, events } = renderPlayer({
      dock: true,
      wrap: (player) => () => <>{player({})}<Notice title="Added to the Library" onClose={() => undefined} /></>,
    });
    await waitFor(() => expect(gateway.updateNativeVideoViewport).toHaveBeenCalled(), { timeout: PATIENCE_MS });
    expect(reported(gateway)).toEqual([[882, 583, 380, 49]]);

    act(() => events.listener?.({ ...nativeState("fullscreen"), fullscreen: true, readyState: 4 }));
    await waitFor(() => expect(reported(gateway)).toEqual([[16, 16, 40, 36], [160, 621, 960, 77]]), { timeout: PATIENCE_MS });
  });

  it("offers to open a video it cannot decode in a video player", async () => {
    const { gateway, events } = renderPlayer();
    await waitFor(() => expect(events.listener).toBeTypeOf("function"));

    act(() => events.listener?.(nativeState("error")));

    fireEvent.click(await screen.findByRole("button", { name: "Open in a video player" }));
    expect(gateway.openVideoExternally).toHaveBeenCalledWith("session-1", 0);
  });
});

describe("VideoPlayer in the page", () => {
  it("leaves full screen first and the page next with the arrow at the top left", async () => {
    const giveBack = vi.fn(async () => undefined);
    const onBack = vi.fn();
    renderPlayer({
      inPage: true,
      enterWindowFullscreen: vi.fn(async () => giveBack),
      wrap: (player) => () => player({ onBack }),
    });
    const click = (name: string) => act(async () => {
      fireEvent.click(screen.getByRole("button", { name }));
    });
    await act(async () => {
      fireEvent.keyDown(document.body, { key: "f" });
    });
    await click("Exit full screen");
    expect(giveBack).toHaveBeenCalledOnce();
    expect(onBack).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: "Exit full screen" })).toBeNull();

    await click("Back to Library");
    expect(onBack).toHaveBeenCalledOnce();
  });

  it("reads the loaded ranges once, as they can shrink between two reads", () => {
    let playback: ReturnType<typeof useMediaPlayback> | undefined;
    const uncaught = vi.fn((event: ErrorEvent) => event.preventDefault());
    window.addEventListener("error", uncaught);
    try {
      renderPlayer({
        inPage: true,
        wrap: (player) => function Page() {
          playback = useMediaPlayback();
          return player({});
        },
      });
      const video = document.querySelector("video")!;
      const reads = [timeRanges([0, 12], [40, 50]), timeRanges([0, 12])];
      Object.defineProperty(video, "buffered", {
        configurable: true,
        get: () => (reads.length > 1 ? reads.shift() : reads[0]),
      });

      fireEvent.progress(video);
      expect(uncaught).not.toHaveBeenCalled();
      expect(playback?.bufferedSeconds).toBe(12);
    } finally {
      window.removeEventListener("error", uncaught);
    }
  });

  it("takes the app's window full screen where the gateway offers it, and gives it back", async () => {
    const giveBack = vi.fn(async () => undefined);
    const enterWindowFullscreen = vi.fn(async () => giveBack);
    const press = (key: string) => act(async () => {
      fireEvent.keyDown(document.body, { key });
    });
    renderPlayer({ inPage: true, enterWindowFullscreen });
    const page = document.querySelector<HTMLElement>(".video-player-page")!;

    await press("f");
    expect(enterWindowFullscreen).toHaveBeenCalledOnce();
    expect(page.classList.contains("is-fullscreen")).toBe(true);
    expect(page.dataset.fullscreen).toBe("");
    await press("Escape");
    expect(giveBack).toHaveBeenCalledOnce();
    expect(page.classList.contains("is-fullscreen")).toBe(false);

    await press("f");
    cleanup();
    expect(giveBack).toHaveBeenCalledTimes(2);
  });

  it("takes the page's frame full screen with its key, leaves with Escape, and gives it back when it goes", async () => {
    let shown: Element | null = null;
    const change = (element: Element | null) => {
      shown = element;
      document.dispatchEvent(new Event("fullscreenchange"));
    };
    Object.defineProperty(document, "fullscreenElement", { configurable: true, get: () => shown });
    Object.defineProperty(document, "exitFullscreen", { configurable: true, value: async () => change(null) });
    Object.defineProperty(HTMLElement.prototype, "requestFullscreen", {
      configurable: true,
      async value(this: Element) {
        change(this);
      },
    });
    const press = (key: string) => act(async () => {
      fireEvent.keyDown(document.body, { key });
    });
    try {
      renderPlayer({ inPage: true });
      const page = document.querySelector(".video-player-page")!;

      await press("f");
      expect(shown).toBe(page);
      expect(page.classList.contains("is-fullscreen")).toBe(true);
      await press("Escape");
      expect(shown).toBeNull();
      expect(page.classList.contains("is-fullscreen")).toBe(false);

      await press("f");
      cleanup();
      expect(shown).toBeNull();
    } finally {
      Reflect.deleteProperty(document, "fullscreenElement");
      Reflect.deleteProperty(document, "exitFullscreen");
      Reflect.deleteProperty(HTMLElement.prototype, "requestFullscreen");
    }
  });
});

type PlayerCallbacks = Partial<Pick<Parameters<typeof VideoPlayer>[0], "onRepeatMode" | "onShuffle" | "onBack">>;

function renderPlayer({
  wrap,
  inPage = false,
  dock = false,
  enterWindowFullscreen,
}: {
  enterWindowFullscreen?: LibraryGateway["enterWindowFullscreen"];
  /** The page's own video element, as on the Chromium build. */
  inPage?: boolean;
  /** The launcher's player bar below the page. */
  dock?: boolean;
  wrap?: (player: (callbacks: PlayerCallbacks) => ReactElement) => () => ReactElement;
} = {}) {
  const events: { listener?: (state: NativeVideoState) => void } = {};
  const gateway = {
    mediaAssetUrl: vi.fn(() => "http://dla-media.localhost/session-1/0"),
    openNativeVideo: inPage ? undefined : vi.fn().mockResolvedValue({ surfaceId: "surface-1", subtitles: [] }),
    updateNativeVideoViewport: vi.fn().mockResolvedValue(undefined),
    controlNativeVideo: vi.fn().mockResolvedValue(undefined),
    closeNativeVideo: vi.fn().mockResolvedValue(undefined),
    subscribeNativeVideoState: vi.fn(async (listener: (state: NativeVideoState) => void) => {
      events.listener = listener;
      return () => {};
    }),
    nativeVideoChrome: "page" as const,
    openVideoExternally: vi.fn().mockResolvedValue(undefined),
    enterWindowFullscreen,
    updateMediaProgress: vi.fn().mockResolvedValue(undefined),
  };
  const item: MediaSessionItem = {
    ordinal: 0,
    installationId: "installation-1",
    workCode: "RJ00000102",
    relativePath: "WBunny.mp4",
    mediaType: "video",
    sizeBytes: 1_031_611_835,
    discNumber: null,
    trackNumber: null,
    bonus: false,
  };
  const session: MediaSession = {
    id: "session-1",
    kind: "work",
    installationId: "installation-1",
    action: "play_video",
    status: "active",
    repeatMode: "off",
    shuffle: false,
    items: [item],
    progress: { itemOrdinal: 0, positionMs: 0, durationMs: null, completed: false, updatedAt: "2026-11-01T00:00:00Z" },
    openedAt: "2026-11-01T00:00:00Z",
    updatedAt: "2026-11-01T00:00:00Z",
    endedAt: null,
    error: null,
  };
  const items = [item];
  const posterUrls: string[] = [];
  const player = (callbacks: PlayerCallbacks) => (
    <VideoPlayer
      gateway={gateway}
      session={session}
      installationName="Test work"
      items={items}
      currentOrdinal={0}
      positionMs={0}
      durationMs={null}
      completed={false}
      autoPlay={false}
      repeatMode="off"
      shuffle={false}
      saveError=""
      closing={false}
      posterUrls={posterUrls}
      onChoose={vi.fn()}
      onProgress={vi.fn()}
      onPlaybackState={vi.fn()}
      onEnded={vi.fn()}
      onRepeatMode={callbacks.onRepeatMode ?? vi.fn()}
      onShuffle={callbacks.onShuffle ?? vi.fn()}
      onBack={callbacks.onBack ?? vi.fn()}
    />
  );
  const Page = wrap ? wrap(player) : () => player({});
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <PresentationProvider>
        <KeyBindingsProvider>
          <MediaPlaybackProvider gateway={gateway as unknown as LibraryGateway}>
            <Page />
            {dock ? <MediaDock shownPlayer="installation-1" onOpenPlayer={vi.fn()} /> : null}
          </MediaPlaybackProvider>
        </KeyBindingsProvider>
      </PresentationProvider>
    </QueryClientProvider>,
  );
  return { gateway, events };
}

function timeRanges(...ranges: Array<[start: number, end: number]>): TimeRanges {
  const bound = (index: number, side: 0 | 1) => {
    const range = ranges[index];
    if (!range) throw new DOMException(`The index provided (${index}) is too large`, "IndexSizeError");
    return range[side];
  };
  return { length: ranges.length, start: (index) => bound(index, 0), end: (index) => bound(index, 1) };
}

function nativeState(kind: NativeVideoState["kind"]): NativeVideoState {
  return {
    surfaceId: "surface-1",
    sessionId: "session-1",
    ordinal: 0,
    kind,
    positionSeconds: 0,
    durationSeconds: null,
    paused: true,
    ended: false,
    readyState: 0,
    errorCode: 4,
    subtitleTrack: null,
    actionOrdinal: null,
    fullscreen: false,
  };
}
