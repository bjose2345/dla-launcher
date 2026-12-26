// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { Profiler, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { KeyBindingsProvider } from "../../preferences/KeyBindingsProvider";
import { PresentationProvider } from "../../preferences/PresentationProvider";
import { fakeMediaSessions, playTo } from "../../test/fakeMediaSessions";
import type { CatalogDetailGateway } from "../catalog/types";
import { DrawerPlaybackProvider, useDrawerPlayback, type DrawerPlayback } from "./drawerPlayback";
import { LibraryPage } from "./LibraryPage";
import {
  MediaPlaybackProvider,
  useMediaPlayback,
  usePlaybackPart,
  usePlaybackReader,
  type MediaPlaybackValue,
} from "./MediaPlaybackProvider";
import { NowPlayingBars } from "./NowPlayingBars";
import { ReaderProvider } from "./ReaderProvider";
import type { Installation, LibraryGateway, LibraryShelves, MediaSession } from "./types";

const AT = "2026-12-25T00:00:00Z";
let player: () => MediaPlaybackValue;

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

function session(shuffle = false): MediaSession {
  return {
    id: "media-audio",
    kind: "work",
    installationId: "playing",
    action: "play_audio",
    status: "active",
    repeatMode: "off",
    shuffle,
    items: [0, 1, 2].map((ordinal) => ({
      ordinal,
      installationId: "playing",
      workCode: null,
      relativePath: `mp3/${ordinal}.mp3`,
      mediaType: "audio",
      sizeBytes: 1,
      discNumber: null,
      trackNumber: ordinal + 1,
      bonus: false,
    })),
    progress: { itemOrdinal: 0, positionMs: 0, durationMs: null, completed: false, updatedAt: AT },
    openedAt: AT,
    updatedAt: AT,
    endedAt: null,
    error: null,
  };
}

function Reader() {
  player = usePlaybackReader();
  return null;
}

function Time() {
  return <output data-testid="time">{useMediaPlayback().positionSeconds}</output>;
}

/** The children beside what shows the time, and how often anything among them has rendered. */
function renderWith(children: ReactNode, { shuffle = false, gateway = {} }: { shuffle?: boolean; gateway?: object } = {}) {
  const commits = vi.fn();
  const sessions = fakeMediaSessions(session(shuffle));
  const library = {
    ...sessions.gateway,
    mediaAssetUrl: (id: string, ordinal: number) => `dla-media://localhost/${id}/${ordinal}`,
    ...gateway,
  } as unknown as LibraryGateway;
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const view = render(
    <QueryClientProvider client={client}>
      <PresentationProvider>
        <KeyBindingsProvider>
          <MediaPlaybackProvider gateway={library}>
            <Reader />
            <Time />
            <ReaderProvider gateway={library}>
              <Profiler id="page" onRender={commits}>{children}</Profiler>
            </ReaderProvider>
          </MediaPlaybackProvider>
        </KeyBindingsProvider>
      </PresentationProvider>
    </QueryClientProvider>,
  );
  const audio = () => view.container.querySelector("audio")!;
  return {
    ...view,
    audio,
    commits,
    play: async () => {
      await act(async () => void await player().openWork("playing"));
      await playTo(audio(), 1);
      await act(async () => undefined);
      commits.mockClear();
    },
    tickTo: async (seconds: number) => {
      await playTo(audio(), seconds);
      expect(screen.getByTestId("time").textContent).toBe(String(seconds));
    },
  };
}

describe("usePlaybackPart", () => {
  it("renders again for its own part only, and reads the player as it stands", async () => {
    function Parts() {
      const playing = usePlaybackPart((playback) => playback.playing);
      const path = usePlaybackPart((playback) => playback.item?.relativePath ?? "none");
      return <p data-testid="parts">{`${path} ${playing}`}</p>;
    }
    const page = renderWith(<Parts />);
    expect(screen.getByTestId("parts").textContent).toBe("none false");
    await page.play();
    expect(screen.getByTestId("parts").textContent).toBe("mp3/0.mp3 true");

    for (const seconds of [2, 3.5, 5]) await page.tickTo(seconds);
    expect(page.commits).not.toHaveBeenCalled();
    expect(player().positionSeconds).toBe(5);

    await act(async () => player().step(1));
    expect(screen.getByTestId("parts").textContent).toBe("mp3/1.mp3 true");
  });

  it("keeps the order of a shuffled list the same object from tick to tick", async () => {
    function Items() {
      return <p>{usePlaybackPart((playback) => playback.items).length}</p>;
    }
    const page = renderWith(<Items />, { shuffle: true });
    await page.play();

    for (const seconds of [2, 3, 4]) await page.tickTo(seconds);

    expect(page.commits).not.toHaveBeenCalled();
  });
});

it("the drawer reads the relayed player before the app's own", async () => {
  function Speed() {
    return <p data-testid="speed">{useDrawerPlayback((playback) => playback.playbackRate)}</p>;
  }
  const relayed = { playbackRate: 1.5 } as DrawerPlayback;
  renderWith(<DrawerPlaybackProvider value={relayed}><Speed /></DrawerPlaybackProvider>);
  expect(screen.getByTestId("speed").textContent).toBe("1.5");
  cleanup();

  renderWith(<Speed />);
  expect(screen.getByTestId("speed").textContent).toBe("1");
  await act(async () => player().setPlaybackRate(1.25));
  expect(screen.getByTestId("speed").textContent).toBe("1.25");
});

it("the bars on a cover follow play and pause of their own work, not the time", async () => {
  const page = renderWith(<><NowPlayingBars installationId="playing" /><NowPlayingBars installationId="other" /></>);
  await page.play();
  const bars = () => [...page.container.querySelectorAll(".now-playing-eq")].map((bar) => bar.className);
  expect(bars()).toEqual(["now-playing-eq is-playing"]);

  await page.tickTo(2);
  await page.tickTo(3);
  expect(page.commits).not.toHaveBeenCalled();

  await act(async () => void page.audio().dispatchEvent(new Event("pause")));
  expect(bars()).toEqual(["now-playing-eq is-paused"]);
});

describe("the Library while audio plays", () => {
  function installation(id: string): Installation {
    return {
      id,
      scanRootId: null,
      rootPath: `/library/${id}`,
      platform: "linux",
      status: "ready",
      detection: {
        sourceScanSessionId: null,
        catalogIdentity: null,
        suggestedStatus: "ready",
        contentItems: [{ relativePath: "mp3/0.mp3", kind: "audio", sizeBytes: 1, installationKind: null }],
        launchCandidates: [],
        packageInspection: null,
      },
      overrides: {
        catalogIdentity: null, customTitle: id, preferredAction: "play_audio", contentItems: [], reviewedAt: AT,
      },
      discoveredAt: AT,
      updatedAt: AT,
    } as unknown as Installation;
  }

  function renderLibrary(featured: string) {
    const shelves: LibraryShelves = {
      installations: [installation("playing"), installation("other")],
      recent: [{ installationId: featured, action: "play_audio", kind: "media_session", occurredAt: AT, active: false }],
      continueItems: [{
        installationId: featured,
        action: "play_audio",
        relativePath: "mp3/0.mp3",
        positionMs: 10_000,
        durationMs: 40_000,
        completed: false,
        updatedAt: AT,
      }],
      neverLaunched: [],
      unfinished: [],
      launchTotals: [],
    };
    const gateway = {
      readShelves: vi.fn().mockResolvedValue(shelves),
      listRecentLaunches: vi.fn().mockResolvedValue([]),
      readLocalPersonalization: vi.fn().mockResolvedValue({
        favorites: [], becauseYou: [], voiceMix: [], activityWorkCount: 0,
        voiceActivityWorkCount: 0, becauseYouMinimum: 2, voiceMixMinimum: 2,
      }),
      readPreparedPackages: vi.fn().mockResolvedValue([]),
      readInstallationHealths: vi.fn().mockResolvedValue([]),
      listWorkPreferences: vi.fn().mockResolvedValue([]),
      listMediaItems: vi.fn().mockResolvedValue(session().items),
    };
    const catalog = { readWorks: vi.fn().mockResolvedValue([]) } as unknown as CatalogDetailGateway;
    return renderWith(
      <LibraryPage
        gateway={gateway as unknown as LibraryGateway}
        catalogGateway={catalog}
        onManage={vi.fn()}
        onOpenMedia={vi.fn()}
        onOpenWork={vi.fn()}
      />,
      { gateway },
    );
  }
  const bar = () => screen.findByRole<HTMLInputElement>("slider", { name: "Playback position" });

  it("does not render on a tick when the work on its card is another", async () => {
    const page = renderLibrary("other");
    expect((await bar()).value).toBe("10");
    await page.play();

    for (const seconds of [2, 3, 4]) await page.tickTo(seconds);

    expect(page.commits).not.toHaveBeenCalled();
    expect((await bar()).value).toBe("10");
  });

  it("moves the bar of the card of the work playing, seeks there, and goes back to the saved place", async () => {
    const page = renderLibrary("playing");
    await page.play();
    await page.tickTo(20);
    expect((await bar()).value).toBe("20");
    await page.tickTo(21);
    expect((await bar()).value).toBe("21");

    fireEvent.change(await bar(), { target: { value: "30" } });
    fireEvent.pointerUp(await bar());
    expect(page.audio().currentTime).toBe(30);
    await waitFor(() => expect(player().positionSeconds).toBe(30));

    await act(async () => player().close());
    expect((await bar()).value).toBe("10");
  });
});
