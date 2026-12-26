// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useEffect } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { KeyBindingsProvider } from "../../preferences/KeyBindingsProvider";
import { PresentationProvider } from "../../preferences/PresentationProvider";
import type { AudioPanelHost } from "./audioPanel";
import { clickWithPointer as click } from "../../test/clickWithPointer";
import { AudioPlayer } from "./AudioPlayerPage";
import { AudioPlayerStateProvider } from "./AudioPlayerState";
import { MediaDock } from "./MediaDock";
import { MediaPlaybackProvider, useMediaPlayback, type VideoPlaybackRegistration } from "./MediaPlaybackProvider";
import { MiniPlayerProvider } from "./MiniPlayerProvider";
import type { MiniPlayerHost } from "./miniPlayer";
import { CONTROLS_HIDE_DELAY_MS } from "./playerFullscreen";
import type { AudioSubtitles, Installation, LibraryGateway, MediaSession, SubtitleCue } from "./types";

const PANEL_KEY = "dla.library.audio-panel";
const PICTURE_KEY = "dla-launcher:audio-picture:v1:installation-1";

let fullscreenElement: Element | null = null;
const requestFullscreen = vi.fn(async function request(this: Element) {
  fullscreenElement = this;
  document.dispatchEvent(new Event("fullscreenchange"));
});
const exitFullscreen = vi.fn(async () => {
  fullscreenElement = null;
  document.dispatchEvent(new Event("fullscreenchange"));
});

beforeEach(() => {
  fullscreenElement = null;
  requestFullscreen.mockClear();
  exitFullscreen.mockClear();
  Object.defineProperty(document, "fullscreenEnabled", { configurable: true, value: true });
  Object.defineProperty(document, "fullscreenElement", { configurable: true, get: () => fullscreenElement });
  Object.defineProperty(document, "exitFullscreen", { configurable: true, value: exitFullscreen });
  Object.defineProperty(HTMLElement.prototype, "requestFullscreen", { configurable: true, value: requestFullscreen });
  vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue();
  vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => undefined);
  vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => undefined);
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  vi.stubGlobal("fetch", vi.fn().mockResolvedValue({
    ok: true,
    blob: vi.fn().mockResolvedValue(new Blob(["audio"], { type: "audio/mpeg" })),
  }));
  vi.stubGlobal("URL", { ...URL, createObjectURL: vi.fn(() => "blob:audio-track"), revokeObjectURL: vi.fn() });
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  for (const name of ["fullscreenEnabled", "fullscreenElement", "exitFullscreen"]) Reflect.deleteProperty(document, name);
  Reflect.deleteProperty(HTMLElement.prototype, "requestFullscreen");
  window.localStorage.clear();
});

function cue(text: string, romaji?: string): SubtitleCue {
  return { startMs: 0, endMs: 4_000, text, ...(romaji ? { romaji } : {}) };
}

const SUBTITLES: AudioSubtitles = {
  tracks: [
    { id: "file-0", origin: "file", language: "ja", label: "ja", cues: [cue("一行目", "ichigyōme")] },
    { id: "file-1", origin: "file", language: "en", label: "en", cues: [cue("First line")] },
  ],
};

function installation(): Installation {
  return {
    id: "installation-1",
    scanRootId: null,
    rootPath: "/library/voice-work",
    platform: "linux",
    status: "ready",
    detection: {
      sourceScanSessionId: null,
      catalogIdentity: null,
      suggestedStatus: "ready",
      contentItems: [],
      launchCandidates: [],
      packageInspection: null,
    },
    overrides: {
      catalogIdentity: null,
      customTitle: "Test voice work",
      preferredAction: null,
      contentItems: [],
      reviewedAt: "2026-12-21T00:00:00Z",
    },
    discoveredAt: "2026-12-21T00:00:00Z",
    updatedAt: "2026-12-21T00:00:00Z",
  };
}

function session(action: MediaSession["action"] = "play_audio"): MediaSession {
  const video = action === "play_video";
  return {
    id: video ? "media-video" : "media-audio",
    kind: "work",
    installationId: video ? "installation-2" : "installation-1",
    action,
    status: "active",
    repeatMode: "off",
    shuffle: false,
    items: [{
      ordinal: 0,
      installationId: video ? "installation-2" : "installation-1",
      workCode: null,
      relativePath: video ? "movie.mp4" : "mp3/first.mp3",
      mediaType: video ? "video" : "audio",
      sizeBytes: 1024,
      discNumber: null,
      trackNumber: 1,
      bonus: false,
    }],
    progress: { itemOrdinal: 0, positionMs: 0, durationMs: null, completed: false, updatedAt: "2026-12-21T00:00:00Z" },
    openedAt: "2026-12-21T00:00:00Z",
    updatedAt: "2026-12-21T00:00:00Z",
    endedAt: null,
    error: null,
  };
}

function libraryGateway() {
  const opened = session();
  let minimized: (() => void) | null = null;
  return {
    openMediaSession: vi.fn().mockResolvedValue(opened),
    openPersonalizedVoiceQueue: vi.fn(),
    closeMediaSession: vi.fn().mockResolvedValue(undefined),
    updateMediaProgress: vi.fn().mockResolvedValue(opened),
    updateMediaQueueSettings: vi.fn(),
    mediaAssetUrl: vi.fn((sessionId: string, ordinal: number) => `dla-media://localhost/${sessionId}/${ordinal}`),
    readAudioWaveform: vi.fn().mockResolvedValue({ peaks: [0.2, 0.6], durationMs: 60_000 }),
    listInstallationImages: vi.fn().mockResolvedValue([
      { relativePath: "cg/a.png", sizeBytes: 2048 },
      { relativePath: "cg/b.png", sizeBytes: 2048 },
    ]),
    installationImageUrl: vi.fn((id: string, path: string) => `dla-media://localhost/installation/${id}/${path}?thumbnail`),
    installationPictureUrl: vi.fn((id: string, path: string) => `dla-media://localhost/installation/${id}/${path}`),
    readAudioSubtitles: vi.fn().mockResolvedValue(SUBTITLES),
    subscribeWindowMinimized: vi.fn((listener: () => void) => {
      minimized = listener;
      return () => {
        minimized = null;
      };
    }),
    minimize: () => minimized?.(),
    watchesMinimize: () => minimized !== null,
  };
}

function miniHost() {
  let listener: ((event: unknown) => void) | null = null;
  const host = {
    readMiniPlayer: vi.fn(async () => ({ available: true, running: false })),
    showMiniPlayer: vi.fn(async () => ({ available: true, running: true })),
    hideMiniPlayer: vi.fn(async () => undefined),
    sendMiniPlayerTrack: vi.fn(async () => undefined),
    sendMiniPlayer: vi.fn(),
    watchMinimized: vi.fn(),
    subscribeMiniPlayer: vi.fn((next: (event: unknown) => void) => {
      listener = next;
      return () => {
        listener = null;
      };
    }),
  } satisfies MiniPlayerHost;
  return { host, emit: (event: unknown) => act(() => listener?.(event)) };
}

function panelHost() {
  return {
    openAudioPanel: vi.fn(async () => ({ onTop: false })),
    closeAudioPanel: vi.fn(async () => undefined),
    setAudioPanelOnTop: vi.fn(async (onTop: boolean) => ({ onTop })),
    sendAudioPanelState: vi.fn(),
    subscribeAudioPanelCommands: vi.fn(() => () => undefined),
    subscribeAudioPanelClosed: vi.fn(() => () => undefined),
  } satisfies AudioPanelHost;
}

function VideoStart({ registration }: { registration: VideoPlaybackRegistration }) {
  const { publishVideoPlayback } = useMediaPlayback();
  useEffect(() => publishVideoPlayback(registration), [publishVideoPlayback, registration]);
  return null;
}

/** The app's window, as the Chromium build's gateway takes it full screen. */
function appWindow() {
  let left: (() => void) | null = null;
  const giveBack = vi.fn(async () => {
    left = null;
  });
  const enter = vi.fn(async (onLeft: () => void) => {
    left = onLeft;
    return giveBack;
  });
  return { enter, giveBack, isFull: () => left !== null, leaveByOtherMeans: () => act(async () => left?.()) };
}

async function renderLauncher({ mini, panel, window: ownWindow }: {
  mini?: MiniPlayerHost;
  panel?: AudioPanelHost;
  window?: ReturnType<typeof appWindow>;
} = {}) {
  const gateway = { ...libraryGateway(), enterWindowFullscreen: ownWindow?.enter };
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const onBack = vi.fn();
  const playerPage = { shows: vi.fn(() => true), open: vi.fn() };
  const tree = ({ page = true, video = null }: { page?: boolean; video?: VideoPlaybackRegistration | null } = {}) => (
    <QueryClientProvider client={queryClient}>
      <PresentationProvider>
        <KeyBindingsProvider>
          <MediaPlaybackProvider gateway={gateway}>
            <AudioPlayerStateProvider gateway={gateway as unknown as LibraryGateway} panel={panel}>
              <MiniPlayerProvider host={mini} gateway={gateway} playerPage={playerPage}>
                <div className="app-frame">
                  {page ? (
                    <AudioPlayer
                      gateway={gateway as unknown as LibraryGateway}
                      installation={installation()}
                      session={session()}
                      work={null}
                      onBack={onBack}
                    />
                  ) : <p>Library</p>}
                  <MediaDock shownPlayer={page ? "installation-1" : null} onOpenPlayer={vi.fn()} />
                </div>
                {video ? <VideoStart registration={video} /> : null}
                <input aria-label="Outside the frame" />
              </MiniPlayerProvider>
            </AudioPlayerStateProvider>
          </MediaPlaybackProvider>
        </KeyBindingsProvider>
      </PresentationProvider>
    </QueryClientProvider>
  );
  const view = render(tree());
  await screen.findByRole("region", { name: "Now playing" });
  await screen.findByRole("tab", { name: "Pictures (2)" });
  await waitFor(() => expect(lines(view.container)).toEqual(["First line"]));
  return { gateway, view, onBack, playerPage, show: (state: Parameters<typeof tree>[0]) => view.rerender(tree(state)) };
}

const page = (container: HTMLElement) => container.querySelector<HTMLElement>(".audio-player")!;
const stage = (container: HTMLElement) => container.querySelector<HTMLElement>(".audio-player-stage")!;
const drawer = (container: HTMLElement) => container.querySelector<HTMLElement>(".audio-player-queue")!;
const bar = (container: HTMLElement) => container.querySelector<HTMLElement>(".media-dock")!;
const isFull = (container: HTMLElement) => page(container).classList.contains("is-fullscreen");
const isAway = (container: HTMLElement) => bar(container).classList.contains("is-hidden");

function lines(container: HTMLElement) {
  return [...container.querySelectorAll(".audio-subtitle-text")].map((line) => line.textContent);
}

async function press(key: string, target: Element = document.body) {
  await act(async () => {
    fireEvent.keyDown(target, { key });
  });
}

async function pass(milliseconds: number) {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(milliseconds);
  });
}

describe("audio player full screen", () => {
  it("enters and leaves with the bar's button, the whole frame with it", async () => {
    const { view } = await renderLauncher();
    const button = within(bar(view.container)).getByRole("button", { name: "Full screen" });
    expect(button.getAttribute("title")).toBe("Full screen (F)");
    expect(within(bar(view.container)).queryByRole("button", { name: "Hide panel" })).toBeNull();

    await click(button);

    expect(requestFullscreen.mock.contexts[0]).toBe(view.container.querySelector(".app-frame"));
    expect(isFull(view.container)).toBe(true);
    expect(bar(view.container).classList.contains("is-overlay")).toBe(true);
    expect(isAway(view.container)).toBe(false);
    expect(document.activeElement).toBe(document.body);

    await click(within(bar(view.container)).getByRole("button", { name: "Exit full screen" }));

    expect(isFull(view.container)).toBe(false);
    expect(bar(view.container).classList.contains("is-overlay")).toBe(false);
  });

  it("has no button, key or double click where the webview cannot show it", async () => {
    Object.defineProperty(document, "fullscreenEnabled", { configurable: true, value: false });
    const { view } = await renderLauncher();

    expect(screen.queryByRole("button", { name: "Full screen" })).toBeNull();
    await press("f");
    fireEvent.doubleClick(stage(view.container));
    expect(requestFullscreen).not.toHaveBeenCalled();
  });

  it("enters and leaves with F and a double click on the stage, not on its controls", async () => {
    const { view } = await renderLauncher();

    await press("f");
    expect(isFull(view.container)).toBe(true);
    await press("f");
    expect(isFull(view.container)).toBe(false);

    await act(async () => {
      fireEvent.doubleClick(screen.getByRole("button", { name: "Visual style" }));
      fireEvent.doubleClick(view.container.querySelector(".track-waveform")!);
    });
    expect(isFull(view.container)).toBe(false);
    await act(async () => {
      fireEvent.doubleClick(stage(view.container));
    });
    expect(isFull(view.container)).toBe(true);
    await act(async () => {
      fireEvent.doubleClick(stage(view.container));
    });
    expect(isFull(view.container)).toBe(false);
  });

  it("shows the picture whole and still, and moves it slowly again on the page", async () => {
    window.localStorage.setItem(PICTURE_KEY, JSON.stringify({ picture: "cg/a.png", slideshow: false, drift: true }));
    const { view } = await renderLauncher();
    const fit = () => view.container.querySelector<HTMLElement>(".audio-player-picture.is-whole .is-current")!.dataset.fit;
    expect(fit()).toBe("zoom");

    await press("f");

    expect(fit()).toBe("whole");
    expect(view.container.querySelector(".audio-player-picture.is-whole .audio-player-picture-blur")).toBeTruthy();
    expect(view.container.querySelector<HTMLElement>(".audio-player-workspace")!.dataset.panel).toBe("hidden");

    await press("f");
    expect(fit()).toBe("zoom");
  });

  it("closes an open menu, then the panel, then full screen with Escape, and never the page", async () => {
    const { view, onBack, gateway } = await renderLauncher();
    await press("f");
    await press("t");
    await click(screen.getByRole("button", { name: "Visual style" }));
    expect(screen.getByRole("menu")).toBeTruthy();

    await press("Escape");
    expect(screen.queryByRole("menu")).toBeNull();
    expect(drawer(view.container).hasAttribute("inert")).toBe(false);

    await press("Escape");
    expect(drawer(view.container).hasAttribute("inert")).toBe(true);
    expect(isFull(view.container)).toBe(true);

    await press("Escape");
    expect(isFull(view.container)).toBe(false);
    await press("Escape");
    expect(onBack).not.toHaveBeenCalled();
    expect(gateway.closeMediaSession).not.toHaveBeenCalled();
  });

  it("leaves full screen with the back arrow first, and the page with the next press", async () => {
    const { view, gateway } = await renderLauncher();
    await press("f");
    const topbar = within(view.container.querySelector<HTMLElement>(".audio-player-topbar")!);

    await click(topbar.getByRole("button", { name: "Exit full screen" }));
    expect(isFull(view.container)).toBe(false);
    expect(gateway.closeMediaSession).not.toHaveBeenCalled();

    await click(topbar.getByRole("button", { name: "Back to Library" }));
    expect(gateway.closeMediaSession).toHaveBeenCalledWith("media-audio");
  });

  it("shows the subtitle line of each choice and script, and none when off", async () => {
    const { view } = await renderLauncher();
    await press("f");
    expect(lines(view.container)).toEqual(["First line"]);

    await press("c");
    expect(lines(view.container)).toEqual(["一行目", "First line"]);
    await press("c");
    expect(lines(view.container)).toEqual([]);
    await press("c");
    expect(lines(view.container)).toEqual(["一行目"]);

    const script = async (from: string, to: string) => {
      await click(screen.getByRole("button", { name: "Subtitles (C)" }));
      await click(screen.getByRole("menuitem", { name: `Japanese as, ${from}` }));
      await click(screen.getByRole("menuitemradio", { name: to }));
      await press("Escape");
    };
    await script("Kanji", "Romaji");
    expect(lines(view.container)).toEqual(["ichigyōme"]);
    await script("Romaji", "Kanji + romaji");
    expect(lines(view.container)).toEqual(["一行目ichigyōme"]);
    expect(isFull(view.container)).toBe(true);
  });
});

describe("audio player full screen controls", () => {
  it("leave with the pointer after a moment, and come back with a move or a key", async () => {
    const { view } = await renderLauncher();
    vi.useFakeTimers();
    await press("f");

    await pass(CONTROLS_HIDE_DELAY_MS - 50);
    expect(isAway(view.container)).toBe(false);
    await pass(50);
    expect(isAway(view.container)).toBe(true);
    expect(page(view.container).classList.contains("is-controls-hidden")).toBe(true);

    fireEvent.mouseMove(stage(view.container), { screenX: 10, screenY: 10 });
    expect(isAway(view.container)).toBe(false);
    expect(page(view.container).classList.contains("is-controls-hidden")).toBe(false);
    await pass(CONTROLS_HIDE_DELAY_MS);
    expect(isAway(view.container)).toBe(true);

    fireEvent.mouseMove(stage(view.container), { screenX: 10, screenY: 10 });
    expect(isAway(view.container)).toBe(true);

    await press("Shift");
    expect(isAway(view.container)).toBe(false);
  });

  it("stay while the pointer rests on them and while a menu of theirs is open", async () => {
    const { view } = await renderLauncher();
    vi.useFakeTimers();
    await press("f");

    fireEvent.mouseMove(within(bar(view.container)).getByRole("button", { name: "Mute" }), { screenX: 5, screenY: 5 });
    await pass(CONTROLS_HIDE_DELAY_MS * 3);
    expect(isAway(view.container)).toBe(false);

    await click(screen.getByRole("button", { name: "Visual style" }));
    fireEvent.mouseMove(stage(view.container), { screenX: 9, screenY: 9 });
    await pass(CONTROLS_HIDE_DELAY_MS * 3);
    expect(isAway(view.container)).toBe(false);

    await press("Escape");
    await pass(CONTROLS_HIDE_DELAY_MS);
    expect(isAway(view.container)).toBe(true);
    expect(isFull(view.container)).toBe(true);
  });

  it("never leave on the page itself", async () => {
    const { view } = await renderLauncher();
    vi.useFakeTimers();
    fireEvent.mouseMove(stage(view.container), { screenX: 9, screenY: 9 });
    await pass(CONTROLS_HIDE_DELAY_MS * 3);
    expect(isAway(view.container)).toBe(false);
    expect(page(view.container).className).toBe("audio-player");
  });
});

describe("audio player full screen panel", () => {
  it("floats in and out by the bar's button, T and a click on the picture, moving nothing and keeping the page's choice", async () => {
    const { view } = await renderLauncher();
    const workspace = view.container.querySelector<HTMLElement>(".audio-player-workspace")!;
    await press("f");
    expect(drawer(view.container).hasAttribute("inert")).toBe(true);

    const show = within(bar(view.container)).getByRole("button", { name: "Show panel" });
    expect(show.getAttribute("aria-controls")).toBe(drawer(view.container).id);
    await click(show);
    expect(drawer(view.container).hasAttribute("inert")).toBe(false);
    expect(workspace.dataset.drawer).toBe("floating");
    expect(workspace.dataset.panel).toBe("hidden");

    await click(within(bar(view.container)).getByRole("button", { name: "Hide panel" }));
    expect(drawer(view.container).hasAttribute("inert")).toBe(true);

    await press("t");
    expect(workspace.dataset.drawer).toBe("floating");
    await click(screen.getByRole("tab", { name: "Sound room" }));
    expect(workspace.dataset.drawer).toBe("floating");
    await click(stage(view.container));
    expect(workspace.dataset.drawer).toBeUndefined();
    expect(isFull(view.container)).toBe(true);
    expect(window.localStorage.getItem(PANEL_KEY)).toBeNull();

    await press("t");
    await press("f");
    expect(workspace.dataset.panel).toBe("shown");
    await press("f");
    expect(workspace.dataset.drawer).toBeUndefined();
  });

  it("gives the focus back to the bar's button when it hides from under it", async () => {
    const { view } = await renderLauncher();
    await press("f");
    await press("t");
    screen.getByRole("tab", { name: "Tracks (1)" }).focus();

    await press("Escape", document.activeElement!);

    expect(document.activeElement).toBe(within(bar(view.container)).getByRole("button", { name: "Show panel" }));
  });

  it("leaves a panel in a window of its own alone", async () => {
    const panel = panelHost();
    const { view } = await renderLauncher({ panel });
    panel.closeAudioPanel.mockClear();
    await click(screen.getByRole("button", { name: "Detach panel" }));
    await waitFor(() => expect(drawer(view.container)).toBeNull());

    await press("f");
    expect(isFull(view.container)).toBe(true);
    expect(within(bar(view.container)).queryByRole("button", { name: /panel/ })).toBeNull();
    await press("Escape");

    expect(isFull(view.container)).toBe(false);
    expect(drawer(view.container)).toBeNull();
    expect(panel.closeAudioPanel).not.toHaveBeenCalled();
  });
});

describe("audio player full screen ends", () => {
  it("when the page goes", async () => {
    const { show, view } = await renderLauncher();
    await press("f");
    await act(async () => show({ page: false }));
    expect(fullscreenElement).toBeNull();
    expect(bar(view.container).classList.contains("is-overlay")).toBe(false);
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Full screen" }).disabled).toBe(true);
  });

  it("when the session ends", async () => {
    const { view, onBack } = await renderLauncher();
    await press("f");
    await click(within(bar(view.container)).getByRole("button", { name: "Close player" }));
    expect(fullscreenElement).toBeNull();
    expect(onBack).toHaveBeenCalled();
  });

  it("when a video starts", async () => {
    const { show } = await renderLauncher();
    await press("f");
    const opened = session("play_video");
    const video = {
      session: opened, item: opened.items[0], items: opened.items, playing: true, positionSeconds: 0,
      durationSeconds: 60, volume: 1, fullscreen: false, controlsVisible: true, subtitles: [], setPlaybackRate: vi.fn(),
      close: vi.fn(),
    } as unknown as VideoPlaybackRegistration;
    await act(async () => show({ video }));
    expect(fullscreenElement).toBeNull();
  });

  it("when the launcher is minimized, asked only while it is full screen", async () => {
    const { gateway, view } = await renderLauncher();
    expect(gateway.watchesMinimize()).toBe(false);
    await press("f");
    expect(gateway.watchesMinimize()).toBe(true);
    await act(async () => gateway.minimize());
    expect(isFull(view.container)).toBe(false);
    expect(gateway.watchesMinimize()).toBe(false);
  });

  it("when a window of the app opens outside the frame", async () => {
    const { view } = await renderLauncher();
    await press("f");
    await act(async () => screen.getByLabelText("Outside the frame").focus());
    expect(isFull(view.container)).toBe(false);
  });

  it("before the mini player shows, whose restore lands on the player page", async () => {
    const { host, emit } = miniHost();
    const { view, playerPage } = await renderLauncher({ mini: host });
    await press("f");
    host.showMiniPlayer.mockImplementation(async () => {
      expect(fullscreenElement).toBeNull();
      return { available: true, running: true };
    });

    await click(await within(bar(view.container)).findByRole("button", { name: "Mini player" }));
    await waitFor(() => expect(host.showMiniPlayer).toHaveBeenCalledOnce());
    expect(host.showMiniPlayer).toHaveBeenCalledWith(expect.anything(), null, true);

    emit({ kind: "minimized", minimized: true });
    emit({ kind: "command", name: "restore" });
    emit({ kind: "minimized", minimized: false });

    expect(isFull(view.container)).toBe(false);
    expect(page(view.container)).toBeTruthy();
    expect(playerPage.open).not.toHaveBeenCalled();
    expect(requestFullscreen).toHaveBeenCalledOnce();
  });
});

describe("audio player full screen of the app's window", () => {
  const frame = (container: HTMLElement) => container.querySelector<HTMLElement>(".app-frame")!;

  it("never asks the webview for its own, and gives the window back by each way out", async () => {
    Object.defineProperty(document, "fullscreenEnabled", { configurable: true, value: false });
    const own = appWindow();
    const { view } = await renderLauncher({ window: own });
    const topbar = within(view.container.querySelector<HTMLElement>(".audio-player-topbar")!);
    const waysOut = [
      () => press("Escape"),
      () => press("f"),
      () => click(within(bar(view.container)).getByRole("button", { name: "Exit full screen" })),
      () => click(topbar.getByRole("button", { name: "Exit full screen" })),
      () => act(async () => {
        fireEvent.doubleClick(stage(view.container));
      }),
    ];
    for (const [index, wayOut] of waysOut.entries()) {
      await click(within(bar(view.container)).getByRole("button", { name: "Full screen" }));
      expect(own.isFull()).toBe(true);
      expect(isFull(view.container)).toBe(true);
      expect(frame(view.container).dataset.fullscreen).toBe("");
      expect(bar(view.container).classList.contains("is-overlay")).toBe(true);

      await wayOut();
      expect(own.giveBack).toHaveBeenCalledTimes(index + 1);
      expect(isFull(view.container)).toBe(false);
      expect(frame(view.container).dataset.fullscreen).toBeUndefined();
    }
    expect(requestFullscreen).not.toHaveBeenCalled();
    expect(exitFullscreen).not.toHaveBeenCalled();
  });

  it("opens menus inside the frame, and Escape closes the menu, the panel, then full screen", async () => {
    const own = appWindow();
    const { view } = await renderLauncher({ window: own });
    await press("f");
    await press("t");
    await click(screen.getByRole("button", { name: "Subtitles (C)" }));
    const menu = screen.getByRole("menu");
    expect(frame(view.container).contains(menu)).toBe(true);
    act(() => within(menu).getAllByRole("menuitem")[0]!.focus());
    expect(own.isFull()).toBe(true);

    await press("Escape");
    expect(screen.queryByRole("menu")).toBeNull();
    await press("Escape");
    expect(drawer(view.container).hasAttribute("inert")).toBe(true);
    expect(own.isFull()).toBe(true);
    await press("Escape");
    expect(own.isFull()).toBe(false);
  });

  it("leaves when the window left by other means, was minimized, lost the focus to another window of the app, or the page went", async () => {
    const own = appWindow();
    const { gateway, view, show } = await renderLauncher({ window: own });

    await press("f");
    await own.leaveByOtherMeans();
    expect(isFull(view.container)).toBe(false);

    await press("f");
    await act(async () => gateway.minimize());
    expect(isFull(view.container)).toBe(false);

    await press("f");
    await act(async () => screen.getByLabelText("Outside the frame").focus());
    expect(isFull(view.container)).toBe(false);
    act(() => screen.getByLabelText("Outside the frame").blur());

    await press("f");
    await act(async () => show({ page: false }));
    expect(own.isFull()).toBe(false);
    expect(frame(view.container).dataset.fullscreen).toBeUndefined();
    expect(own.giveBack).toHaveBeenCalledTimes(4);
  });

  it("gives the window back when the page went before it changed, and stays on the page when it refuses", async () => {
    let change: () => void = () => undefined;
    const own = appWindow();
    own.enter.mockImplementationOnce(() => Promise.reject(new Error("refused")));
    const { view, show } = await renderLauncher({ window: own });
    await press("f");
    expect(isFull(view.container)).toBe(false);

    own.enter.mockImplementationOnce(() => new Promise((resolve) => {
      change = () => resolve(own.giveBack);
    }));
    await press("f");
    await press("f");
    expect(own.enter).toHaveBeenCalledTimes(2);
    await act(async () => show({ page: false }));
    expect(own.giveBack).not.toHaveBeenCalled();
    await act(async () => change());
    expect(own.giveBack).toHaveBeenCalledOnce();
    expect(frame(view.container).dataset.fullscreen).toBeUndefined();
  });
});
