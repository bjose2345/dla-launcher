// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { KeyBindingsProvider } from "../../preferences/KeyBindingsProvider";
import { PresentationProvider } from "../../preferences/PresentationProvider";
import { AudioPlayer } from "./AudioPlayerPage";
import { AudioPlayerStateProvider } from "./AudioPlayerState";
import { MediaDock } from "./MediaDock";
import { MediaPlaybackProvider, useMediaPlayback } from "./MediaPlaybackProvider";
import { MiniPlayerProvider } from "./MiniPlayerProvider";
import type { MiniPlayerHost } from "./miniPlayer";
import type { CatalogWork } from "../catalog/types";
import type { AudioSubtitles, Installation, LibraryGateway, MediaSession, SubtitleCue } from "./types";

const TITLE = "Test voice work";

beforeEach(() => {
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
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  window.localStorage.clear();
});

function cue(startMs: number, endMs: number, text: string): SubtitleCue {
  return { startMs, endMs, text };
}

const SUBTITLES: Record<number, AudioSubtitles> = {
  0: {
    tracks: [
      { id: "file-0", origin: "file", language: "en", label: "en", cues: [cue(0, 4_000, "First line")] },
    ],
  },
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
      customTitle: TITLE,
      preferredAction: null,
      contentItems: [],
      reviewedAt: "2026-12-21T00:00:00Z",
    },
    discoveredAt: "2026-12-21T00:00:00Z",
    updatedAt: "2026-12-21T00:00:00Z",
  };
}

function session(): MediaSession {
  const track = {
    ordinal: 0,
    installationId: "installation-1",
    workCode: null,
    relativePath: "mp3/first.mp3",
    mediaType: "audio" as const,
    sizeBytes: 1024,
    discNumber: null,
    trackNumber: 1,
    bonus: false,
  };
  return {
    id: "media-audio",
    kind: "work",
    installationId: "installation-1",
    action: "play_audio",
    status: "active",
    repeatMode: "off",
    shuffle: false,
    items: [track, { ...track, ordinal: 1, relativePath: "mp3/second.mp3", trackNumber: 2 }],
    progress: { itemOrdinal: 0, positionMs: 0, durationMs: null, completed: false, updatedAt: "2026-12-21T00:00:00Z" },
    openedAt: "2026-12-21T00:00:00Z",
    updatedAt: "2026-12-21T00:00:00Z",
    endedAt: null,
    error: null,
  };
}

function libraryGateway() {
  const opened = session();
  return {
    openMediaSession: vi.fn().mockResolvedValue(opened),
    openPersonalizedVoiceQueue: vi.fn(),
    closeMediaSession: vi.fn().mockResolvedValue(undefined),
    updateMediaProgress: vi.fn().mockResolvedValue(opened),
    updateMediaQueueSettings: vi.fn(),
    mediaAssetUrl: vi.fn((sessionId: string, ordinal: number) => `dla-media://localhost/${sessionId}/${ordinal}`),
    openAudioSource: vi.fn(async () => {
      const [track] = opened.items;
      return { ...opened, id: "media-bonus", items: [{ ...track!, relativePath: "bonus/talk.mp3" }] };
    }),
    readAudioWaveform: vi.fn().mockResolvedValue({ peaks: [0.2, 0.6], durationMs: 60_000 }),
    listInstallationImages: vi.fn().mockResolvedValue([]),
    installationImageUrl: vi.fn((id: string, path: string) => `dla-media://localhost/installation/${id}/${path}?thumbnail`),
    readAudioSubtitles: vi.fn((_sessionId: string, ordinal: number) =>
      Promise.resolve(SUBTITLES[ordinal] ?? { tracks: [] })),
  };
}

/** The app's side of the bar, as the launcher's events reach the page. */
function miniHost(available = true) {
  let listener: ((event: unknown) => void) | null = null;
  const host = {
    readMiniPlayer: vi.fn(async () => ({ available, running: false })),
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
  return {
    host,
    emit: (event: unknown) => act(() => listener?.(JSON.parse(JSON.stringify(event)))),
  };
}

/** The Library's button for the mixed voice queue. */
function OpenVoiceQueue() {
  const playback = useMediaPlayback();
  return <button type="button" onClick={() => { void playback.openVoiceQueue(); }}>Voice queue</button>;
}

function ChooseBonus() {
  const { openAudioSource } = useMediaPlayback();
  return <button type="button" onClick={() => { void openAudioSource({ kind: "folder", of: "bonus" }); }}>Choose bonus</button>;
}

function renderLauncher(host: MiniPlayerHost, work: CatalogWork | null = null, installed: Installation = installation()) {
  const gateway = libraryGateway();
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  let pageShown = true;
  const playerPage = {
    shows: vi.fn((installationId: string) => pageShown && installationId === "installation-1"),
    open: vi.fn(),
  };
  const tree = (page: boolean) => (
    <QueryClientProvider client={queryClient}>
      <PresentationProvider>
        <KeyBindingsProvider>
          <MediaPlaybackProvider gateway={gateway}>
            <AudioPlayerStateProvider gateway={gateway as unknown as LibraryGateway}>
              <MiniPlayerProvider host={host} gateway={gateway} playerPage={playerPage}>
                {page ? (
                  <AudioPlayer
                    gateway={gateway as unknown as LibraryGateway}
                    installation={installed}
                    session={session()}
                    work={work}
                    onBack={vi.fn()}
                  />
                ) : <p>Library</p>}
                <MediaDock shownPlayer={page ? "installation-1" : null} onOpenPlayer={vi.fn()} />
                <OpenVoiceQueue />
                <ChooseBonus />
              </MiniPlayerProvider>
            </AudioPlayerStateProvider>
          </MediaPlaybackProvider>
        </KeyBindingsProvider>
      </PresentationProvider>
    </QueryClientProvider>
  );
  const view = render(tree(true));
  return {
    gateway,
    view,
    playerPage,
    showPage: (page: boolean) => {
      pageShown = page;
      view.rerender(tree(page));
    },
  };
}

function dock(container: HTMLElement) {
  return within(container.querySelector<HTMLElement>(".media-dock")!);
}

async function findDock(container: HTMLElement) {
  await waitFor(() => expect(container.querySelector(".media-dock")).not.toBeNull());
  return dock(container);
}

async function openMenu(container: HTMLElement) {
  fireEvent.click(dock(container).getByRole("button", { name: "More options" }));
  return within(await within(document.body).findByRole("menu"));
}

const LABELS = {
  title: "Mini player",
  previous: "Previous",
  play: "Play",
  pause: "Pause",
  next: "Next",
  restore: "Show DLA Launcher",
  close: "Close mini player",
  seek: "Playback position",
};

describe("mini player", () => {
  it("is not offered where the app has no program", async () => {
    const { host } = miniHost(false);
    const { view } = renderLauncher(host);
    await (await findDock(view.container)).findByRole("button", { name: "Close player" });
    await waitFor(() => expect(host.readMiniPlayer).toHaveBeenCalled());

    expect(dock(view.container).queryByRole("button", { name: "Mini player" })).toBeNull();
    const menu = await openMenu(view.container);
    expect(menu.queryByRole("menuitemcheckbox", { name: "Show mini player when minimized" })).toBeNull();
    expect(host.watchMinimized).not.toHaveBeenCalled();
    expect(host.showMiniPlayer).not.toHaveBeenCalled();
  });

  it("stays, with the new track and count, when another set of the work's audio plays", async () => {
    const { host } = miniHost();
    const { view } = renderLauncher(host);
    fireEvent.click(await (await findDock(view.container)).findByRole("button", { name: "Mini player" }));
    await waitFor(() => expect(host.sendMiniPlayerTrack).toHaveBeenCalled());
    host.hideMiniPlayer.mockClear();

    fireEvent.click(within(view.container).getByRole("button", { name: "Choose bonus" }));

    await waitFor(() => expect(host.sendMiniPlayerTrack).toHaveBeenLastCalledWith(expect.objectContaining({
      trackTitle: "talk.mp3",
      trackNumber: 1,
      trackCount: 1,
    })));
    expect(host.hideMiniPlayer).not.toHaveBeenCalled();
    expect(host.showMiniPlayer).toHaveBeenCalledTimes(1);
  });

  it("opens from the bottom bar, relays the track, the position and the line, and acts on the bar's presses", async () => {
    const { host, emit } = miniHost();
    const { gateway, view, showPage } = renderLauncher(host);
    const button = await (await findDock(view.container)).findByRole("button", { name: "Mini player" });

    fireEvent.click(button);

    await waitFor(() => expect(host.showMiniPlayer).toHaveBeenCalledWith(LABELS, null, true));
    expect(host.watchMinimized).toHaveBeenLastCalledWith(true);
    await waitFor(() => expect(host.sendMiniPlayerTrack).toHaveBeenCalledWith({
      workTitle: TITLE,
      trackTitle: "first.mp3",
      trackNumber: 1,
      trackCount: 2,
      duration: null,
      covers: [],
    }));
    await waitFor(() => expect(host.sendMiniPlayer).toHaveBeenCalledWith({ type: "line", english: "First line" }));
    expect(host.sendMiniPlayer).toHaveBeenCalledWith(expect.objectContaining({ type: "playback", position: 0 }));

    showPage(false);
    emit({ kind: "seek", position: 2.5 });
    await waitFor(() => expect(gateway.updateMediaProgress)
      .toHaveBeenCalledWith(expect.objectContaining({ itemOrdinal: 0, positionMs: 2_500 })));

    emit({ kind: "command", name: "next" });
    await waitFor(() => expect(host.sendMiniPlayerTrack).toHaveBeenLastCalledWith(expect.objectContaining({
      trackTitle: "second.mp3",
      trackNumber: 2,
    })));
    await waitFor(() => expect(host.sendMiniPlayer).toHaveBeenCalledWith({ type: "line" }));

    emit({ kind: "minimized", minimized: true });
    host.hideMiniPlayer.mockClear();
    emit({ kind: "minimized", minimized: false });

    await waitFor(() => expect(host.hideMiniPlayer).toHaveBeenCalled());
    expect(host.watchMinimized).toHaveBeenLastCalledWith(false);
    expect(host.showMiniPlayer).toHaveBeenCalledTimes(1);
  });

  it("tells the bar of a track once while each saved position brings a new session", async () => {
    const { host, emit } = miniHost();
    const { gateway, view } = renderLauncher(host);
    gateway.updateMediaProgress.mockImplementation(async () => session());
    fireEvent.click(await (await findDock(view.container)).findByRole("button", { name: "Mini player" }));
    await waitFor(() => expect(host.sendMiniPlayerTrack).toHaveBeenCalledTimes(1));

    emit({ kind: "seek", position: 2.5 });
    await waitFor(() => expect(gateway.updateMediaProgress)
      .toHaveBeenCalledWith(expect.objectContaining({ positionMs: 2_500 })));
    emit({ kind: "seek", position: 3 });
    await waitFor(() => expect(gateway.updateMediaProgress)
      .toHaveBeenCalledWith(expect.objectContaining({ positionMs: 3_000 })));
    await waitFor(() => expect(host.sendMiniPlayer)
      .toHaveBeenCalledWith(expect.objectContaining({ type: "playback", position: 3 })));
    await act(async () => {
      await new Promise((resolve) => window.setTimeout(resolve, 50));
    });

    expect(host.sendMiniPlayerTrack).toHaveBeenCalledTimes(1);
  });

  it("shows on each minimize with the switch on, stays away after its close until the next minimize", async () => {
    const { host, emit } = miniHost();
    const { view } = renderLauncher(host);
    await (await findDock(view.container)).findByRole("button", { name: "Mini player" });

    const menu = await openMenu(view.container);
    fireEvent.click(menu.getByRole("menuitemcheckbox", { name: "Show mini player when minimized" }));

    expect(JSON.parse(window.localStorage.getItem("dla.library.audio-mini-player") ?? "{}")).toEqual({ whenMinimized: true });
    await waitFor(() => expect(host.watchMinimized).toHaveBeenLastCalledWith(true));
    expect(host.showMiniPlayer).not.toHaveBeenCalled();

    emit({ kind: "minimized", minimized: true });
    await waitFor(() => expect(host.showMiniPlayer).toHaveBeenCalledWith(LABELS, null, false));

    host.hideMiniPlayer.mockClear();
    emit({ kind: "command", name: "close" });
    await waitFor(() => expect(host.hideMiniPlayer).toHaveBeenCalled());
    emit({ kind: "minimized", minimized: true });
    expect(host.showMiniPlayer).toHaveBeenCalledTimes(1);

    emit({ kind: "minimized", minimized: false });
    emit({ kind: "minimized", minimized: true });
    await waitFor(() => expect(host.showMiniPlayer).toHaveBeenCalledTimes(2));

    emit({ kind: "ended" });
    emit({ kind: "minimized", minimized: true });
    expect(host.showMiniPlayer).toHaveBeenCalledTimes(2);
  });

  it("restores the launcher on the bar's own button without a second bar", async () => {
    const { host, emit } = miniHost();
    const { view } = renderLauncher(host);
    fireEvent.click(await (await findDock(view.container)).findByRole("button", { name: "Mini player" }));
    await waitFor(() => expect(host.showMiniPlayer).toHaveBeenCalledTimes(1));
    emit({ kind: "minimized", minimized: true });

    host.hideMiniPlayer.mockClear();
    emit({ kind: "command", name: "restore" });

    await waitFor(() => expect(host.hideMiniPlayer).toHaveBeenCalled());
    expect(host.watchMinimized).toHaveBeenLastCalledWith(false);
    emit({ kind: "minimized", minimized: true });
    expect(host.showMiniPlayer).toHaveBeenCalledTimes(1);
  });

  it("ends with the session, and goes from the bottom bar when the app gives up on it", async () => {
    const { host, emit } = miniHost();
    const { view } = renderLauncher(host);
    fireEvent.click(await (await findDock(view.container)).findByRole("button", { name: "Mini player" }));
    await waitFor(() => expect(host.sendMiniPlayerTrack).toHaveBeenCalled());

    emit({ kind: "unavailable" });

    await waitFor(() => expect(dock(view.container).queryByRole("button", { name: "Mini player" })).toBeNull());
    expect(host.hideMiniPlayer).toHaveBeenCalled();
    host.hideMiniPlayer.mockClear();
    fireEvent.click(dock(view.container).getByRole("button", { name: "Close player" }));
    await waitFor(() => expect(view.container.querySelector(".media-dock")).toBeNull());
    expect(host.showMiniPlayer).toHaveBeenCalledTimes(1);
  });

  it("draws each track's waveform once, and shows the line only where the track has subtitles", async () => {
    const { host, emit } = miniHost();
    const { gateway, view } = renderLauncher(host);
    gateway.updateMediaProgress.mockImplementation(async () => session());
    fireEvent.click(await (await findDock(view.container)).findByRole("button", { name: "Mini player" }));
    const sent = (type: string) => host.sendMiniPlayer.mock.calls
      .map(([message]) => message)
      .filter((message) => message.type === type);
    const peaks = [...Array<number>(48).fill(0.2), ...Array<number>(48).fill(0.6)];

    await waitFor(() => expect(sent("waveform")).toEqual([{ type: "waveform", peaks }]));
    await waitFor(() => expect(sent("captions")).toEqual([{ type: "captions", on: true }]));
    emit({ kind: "seek", position: 2.5 });
    await waitFor(() => expect(sent("playback")).toContainEqual(expect.objectContaining({ position: 2.5 })));
    expect(sent("waveform")).toHaveLength(1);
    expect(sent("captions")).toHaveLength(1);

    emit({ kind: "command", name: "next" });
    await waitFor(() => expect(sent("waveform")).toHaveLength(2));
    await waitFor(() => expect(sent("captions")).toEqual([
      { type: "captions", on: true },
      { type: "captions", on: false },
    ]));
    expect(gateway.readAudioWaveform).toHaveBeenCalledWith("media-audio", 1, 256);
  });

  it("draws the track's own waveform when a mixed voice queue plays another work", async () => {
    const { host, emit } = miniHost();
    const { gateway, view } = renderLauncher(host);
    const [first, second] = session().items;
    const mix: MediaSession = {
      ...session(),
      id: "media-mix",
      kind: "personalized_voice",
      items: [
        first!,
        { ...first!, ordinal: 1, installationId: "installation-2", relativePath: "voice/01.mp3" },
        { ...second!, ordinal: 2 },
      ],
    };
    const files: Record<string, number> = { "mp3/first.mp3": 0.2, "mp3/second.mp3": 0.4, "voice/01.mp3": 0.8 };
    gateway.readAudioWaveform.mockImplementation((sessionId: string, ordinal: number) => {
      const items = sessionId === mix.id ? mix.items : [];
      const item = items.find((candidate) => candidate.ordinal === ordinal);
      return item
        ? Promise.resolve({ peaks: [files[item.relativePath]!], durationMs: 60_000 })
        : Promise.reject(new Error(`no track ${ordinal}`));
    });
    gateway.openPersonalizedVoiceQueue.mockResolvedValue(mix);
    gateway.updateMediaProgress.mockResolvedValue(mix);
    fireEvent.click(view.getByRole("button", { name: "Voice queue" }));
    fireEvent.click(await (await findDock(view.container)).findByRole("button", { name: "Mini player" }));
    const drawn = () => host.sendMiniPlayer.mock.calls
      .map(([message]) => message)
      .filter((message) => message.type === "waveform")
      .map((message) => message.peaks[0]);
    await waitFor(() => expect(drawn()).toEqual([0.2]));

    emit({ kind: "command", name: "next" });
    await waitFor(() => expect(drawn()).toHaveLength(2));
    expect(drawn()).toEqual([0.2, 0.8]);

    emit({ kind: "command", name: "next" });
    await waitFor(() => expect(drawn()).toHaveLength(3));
    expect(drawn()).toEqual([0.2, 0.8, 0.4]);
  });

  it("tells captions on change only, and a new bar its waveform and captions anew", async () => {
    const { host, emit } = miniHost();
    const { gateway, view } = renderLauncher(host);
    gateway.readAudioSubtitles.mockImplementation(() => Promise.resolve(SUBTITLES[0]!));
    fireEvent.click(await (await findDock(view.container)).findByRole("button", { name: "Mini player" }));
    const sent = (type: string) => host.sendMiniPlayer.mock.calls
      .map(([message]) => message)
      .filter((message) => message.type === type);
    await waitFor(() => expect(sent("waveform")).toHaveLength(1));
    await waitFor(() => expect(sent("captions")).toHaveLength(1));

    emit({ kind: "command", name: "next" });
    await waitFor(() => expect(sent("waveform")).toHaveLength(2));
    await act(async () => {
      await new Promise((resolve) => window.setTimeout(resolve, 50));
    });
    expect(sent("captions")).toEqual([{ type: "captions", on: true }]);

    emit({ kind: "command", name: "restore" });
    await waitFor(() => expect(host.hideMiniPlayer).toHaveBeenCalled());
    fireEvent.click(dock(view.container).getByRole("button", { name: "Mini player" }));
    await waitFor(() => expect(host.showMiniPlayer).toHaveBeenCalledTimes(2));

    await waitFor(() => expect(sent("waveform")).toHaveLength(3));
    await waitFor(() => expect(sent("captions")).toEqual([
      { type: "captions", on: true },
      { type: "captions", on: true },
    ]));
  });

  it("names the work's pictures in the page's own form, every thumbnail before the main one", async () => {
    const { host } = miniHost();
    const page = (source: string) => `http://dla-cover.localhost/${encodeURIComponent(source)}`;
    const work = {
      code: "RJ00000101",
      title: TITLE,
      mainImageUrls: [page("https://img.dlsite.jp/main.jpg")],
      thumbnailUrls: [page("https://img.dlsite.jp/small-1.jpg"), page("https://img.dlsite.jp/small-2.jpg")],
      circles: [],
      tags: [],
      voiceActors: [],
    } as unknown as CatalogWork;
    const { view } = renderLauncher(host, work);
    fireEvent.click(await (await findDock(view.container)).findByRole("button", { name: "Mini player" }));

    await waitFor(() => expect(host.sendMiniPlayerTrack).toHaveBeenCalledWith(expect.objectContaining({
      covers: [
        { kind: "thumbnail", url: page("https://img.dlsite.jp/small-1.jpg") },
        { kind: "thumbnail", url: page("https://img.dlsite.jp/small-2.jpg") },
        { kind: "catalog", url: page("https://img.dlsite.jp/main.jpg") },
      ],
    })));
  });

  it("names a catalog work as the Library does, on the page and on the bar, not by its code", async () => {
    const { host } = miniHost();
    const page = (source: string) => `dla-cover://localhost/${encodeURIComponent(source)}`;
    const work = {
      code: "RJ00000104",
      title: "テスト作品",
      titleEnglish: "",
      mainImageUrls: [page("https://img.dlsite.jp/main.jpg")],
      thumbnailUrls: [page("https://img.dlsite.jp/small.jpg")],
      circles: [],
      tags: [],
      voiceActors: [],
    } as unknown as CatalogWork;
    const identified = installation();
    identified.overrides = {
      ...identified.overrides,
      customTitle: null,
      catalogIdentity: { kind: "catalog_work", workCode: "RJ00000104" },
    };
    const { view } = renderLauncher(host, work, identified);

    await waitFor(() => expect(view.container.querySelector(".audio-player-title strong")?.textContent).toBe("テスト作品"));
    fireEvent.click(await (await findDock(view.container)).findByRole("button", { name: "Mini player" }));
    await waitFor(() => expect(host.sendMiniPlayerTrack).toHaveBeenCalledWith(expect.objectContaining({
      workTitle: "テスト作品",
      covers: [
        { kind: "thumbnail", url: page("https://img.dlsite.jp/small.jpg") },
        { kind: "catalog", url: page("https://img.dlsite.jp/main.jpg") },
      ],
    })));
    expect(view.container.textContent).not.toContain("RJ00000104");
  });

  it("opens the player page on the bar's restore from another page, and stays put on it", async () => {
    const { host, emit } = miniHost();
    const { view, playerPage, showPage } = renderLauncher(host);
    fireEvent.click(await (await findDock(view.container)).findByRole("button", { name: "Mini player" }));
    await waitFor(() => expect(host.sendMiniPlayerTrack).toHaveBeenCalled());

    emit({ kind: "command", name: "restore" });
    expect(playerPage.open).not.toHaveBeenCalled();

    showPage(false);
    fireEvent.click(dock(view.container).getByRole("button", { name: "Mini player" }));
    await waitFor(() => expect(host.showMiniPlayer).toHaveBeenCalledTimes(2));
    emit({ kind: "minimized", minimized: true });
    emit({ kind: "command", name: "restore" });

    expect(playerPage.open).toHaveBeenCalledTimes(1);
    expect(playerPage.open).toHaveBeenCalledWith("installation-1");
  });

  it("leaves the page as it is when the launcher comes back by the desktop's own control", async () => {
    const { host, emit } = miniHost();
    const { view, playerPage, showPage } = renderLauncher(host);
    fireEvent.click(await (await findDock(view.container)).findByRole("button", { name: "Mini player" }));
    await waitFor(() => expect(host.sendMiniPlayerTrack).toHaveBeenCalled());
    showPage(false);

    emit({ kind: "minimized", minimized: true });
    emit({ kind: "minimized", minimized: false });

    await waitFor(() => expect(host.hideMiniPlayer).toHaveBeenCalled());
    expect(playerPage.open).not.toHaveBeenCalled();
  });

  it("quits the bar when the listener closes the player", async () => {
    const { host } = miniHost();
    const { view } = renderLauncher(host);
    fireEvent.click(await (await findDock(view.container)).findByRole("button", { name: "Mini player" }));
    await waitFor(() => expect(host.sendMiniPlayerTrack).toHaveBeenCalled());
    host.hideMiniPlayer.mockClear();

    fireEvent.click(dock(view.container).getByRole("button", { name: "Close player" }));

    await waitFor(() => expect(host.hideMiniPlayer).toHaveBeenCalled());
    expect(host.watchMinimized).toHaveBeenLastCalledWith(false);
  });
});
