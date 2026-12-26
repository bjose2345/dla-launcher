// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { KeyBindingsProvider } from "../../preferences/KeyBindingsProvider";
import { PresentationProvider } from "../../preferences/PresentationProvider";
import { FakeAudioContext, reachable, straightPath, type FakeFilter } from "../../test/fakeAudioContext";
import { DEFAULT_EQUALIZER, choiceGains } from "./equalizer";
import { MediaDock } from "./MediaDock";
import { MediaPlaybackProvider } from "./MediaPlaybackProvider";
import type { LibraryGateway, MediaSession, MediaSessionItem } from "./types";
import { VideoPlayer } from "./VideoPlayer";

const STORAGE_KEY = "dla.library.audio-sound-room";
const NIGHT = { on: true, choice: "night", custom: null };

const paused = new WeakMap<HTMLMediaElement, boolean>();
let contexts: FakeAudioContext[];
let play: ReturnType<typeof vi.fn>;

beforeEach(() => {
  contexts = [];
  vi.stubGlobal("AudioContext", vi.fn(function AudioContextMock() {
    const context = new FakeAudioContext();
    contexts.push(context);
    return context;
  }));
  vi.stubGlobal("fetch", vi.fn().mockResolvedValue({ ok: true, status: 200 }));
  play = vi.spyOn(HTMLMediaElement.prototype, "play").mockImplementation(async function mock(this: HTMLMediaElement) {
    paused.set(this, false);
    fireEvent.play(this);
  }) as unknown as ReturnType<typeof vi.fn>;
  vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(function mock(this: HTMLMediaElement) {
    paused.set(this, true);
    fireEvent.pause(this);
  });
  vi.spyOn(HTMLMediaElement.prototype, "paused", "get").mockImplementation(function mock(this: HTMLMediaElement) {
    return paused.get(this) ?? true;
  });
  vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => undefined);
  vi.spyOn(HTMLMediaElement.prototype, "readyState", "get").mockReturnValue(HTMLMediaElement.HAVE_ENOUGH_DATA);
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function item(ordinal: number): MediaSessionItem {
  return {
    ordinal,
    installationId: "installation-1",
    workCode: "RJ00000001",
    relativePath: `film-${ordinal}.mp4`,
    mediaType: "video",
    sizeBytes: 1_024,
    discNumber: null,
    trackNumber: null,
    bonus: false,
  };
}

const ITEMS = Array.from({ length: 11 }, (_, ordinal) => item(ordinal));
const POSTERS: string[] = [];
const nothing = () => undefined;
const SESSION: MediaSession = {
  id: "session-1",
  kind: "work",
  installationId: "installation-1",
  action: "play_video",
  status: "active",
  repeatMode: "off",
  shuffle: false,
  items: ITEMS,
  progress: { itemOrdinal: 0, positionMs: 0, durationMs: null, completed: false, updatedAt: "2026-12-24T00:00:00Z" },
  openedAt: "2026-12-24T00:00:00Z",
  updatedAt: "2026-12-24T00:00:00Z",
  endedAt: null,
  error: null,
};

function renderVideo({ equalizer, native = false }: { equalizer?: object; native?: boolean } = {}) {
  window.localStorage.setItem(STORAGE_KEY, JSON.stringify({
    sounds: { softRain: { on: true, volume: 1 } }, balance: 0.5, tone: 1, equalizer,
  }));
  const gateway = {
    mediaAssetUrl: (_session: string, ordinal: number) => `dla-media://localhost/session-1/${ordinal}`,
    enterWindowFullscreen: vi.fn(async () => async () => undefined),
    updateMediaProgress: vi.fn().mockResolvedValue(undefined),
    ...(native ? {
      openNativeVideo: vi.fn().mockResolvedValue({ surfaceId: "surface-1", subtitles: [] }),
      updateNativeVideoViewport: vi.fn().mockResolvedValue(undefined),
      controlNativeVideo: vi.fn().mockResolvedValue(undefined),
      closeNativeVideo: vi.fn().mockResolvedValue(undefined),
      subscribeNativeVideoState: vi.fn(async () => nothing),
    } : {}),
  } as unknown as LibraryGateway;
  function Page() {
    const [ordinal, setOrdinal] = useState(0);
    return (
      <>
        <button type="button" onClick={() => setOrdinal((current) => current + 1)}>Next film</button>
        <VideoPlayer
          gateway={gateway}
          session={SESSION}
          installationName="Test work"
          items={ITEMS}
          currentOrdinal={ordinal}
          positionMs={0}
          durationMs={null}
          completed={false}
          autoPlay
          repeatMode="off"
          shuffle={false}
          saveError=""
          closing={false}
          posterUrls={POSTERS}
          onChoose={nothing}
          onProgress={nothing}
          onPlaybackState={nothing}
          onEnded={nothing}
          onRepeatMode={nothing}
          onShuffle={nothing}
          onBack={nothing}
        />
      </>
    );
  }
  return render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <PresentationProvider>
        <KeyBindingsProvider>
          <MediaPlaybackProvider gateway={gateway}>
            <div className="app-frame">
              <Page />
              <MediaDock shownPlayer="installation-1" onOpenPlayer={nothing} />
            </div>
          </MediaPlaybackProvider>
        </KeyBindingsProvider>
      </PresentationProvider>
    </QueryClientProvider>,
  );
}

const video = () => document.querySelector("video")!;
const equalizerButton = () => screen.queryByRole("button", { name: /^Equalizer/ });

async function start() {
  const plays = play.mock.calls.length;
  await act(async () => {
    fireEvent.loadedMetadata(video());
    fireEvent.canPlay(video());
  });
  await waitFor(() => expect(play.mock.calls.length).toBeGreaterThan(plays));
}

function choose(name: string) {
  fireEvent.click(equalizerButton()!);
  fireEvent.click(screen.getByRole("radio", { name }));
  fireEvent.keyDown(document.activeElement!, { key: "Escape" });
}

const bands = (context: FakeAudioContext) => context.ofKind("filter").slice(1) as FakeFilter[];

describe("equalizer in the video player", () => {
  it("is offered for the page's own video and not for one a window of its own plays", async () => {
    const page = renderVideo();
    expect(equalizerButton()).toBeTruthy();
    page.unmount();

    renderVideo({ native: true, equalizer: NIGHT });
    expect(await screen.findByRole("button", { name: "More options" })).toBeTruthy();
    expect(equalizerButton()).toBeNull();
    expect(contexts).toHaveLength(0);
  });

  it("makes no graph while it is off or flat, whatever the sound room holds for the voice", async () => {
    for (const equalizer of [undefined, { ...NIGHT, on: false }, { on: true, choice: "custom", custom: Array(10).fill(0) }]) {
      const view = renderVideo({ equalizer });
      await start();
      expect(contexts).toHaveLength(0);
      view.unmount();
    }
  });

  it("plays through the ten bands before the video starts, without Balance, Tone or a background sound", async () => {
    renderVideo({ equalizer: NIGHT });
    let capturedAtPlay: unknown;
    play.mockImplementation(async () => {
      capturedAtPlay = contexts[0]?.elementSources[0]?.element;
    });
    await start();

    expect(capturedAtPlay).toBe(video());
    const [context] = contexts;
    const source = context!.elementSources[0]!.node;
    expect(straightPath(source).slice(0, 13)).toEqual(["element-source", "gain", ...Array(10).fill("filter"), "filter"]);
    expect(bands(context!).map((band) => band.gain.value)).toEqual([-6, -4, -2, 0, 1, 1, 0, -2, -4, -5]);
    expect((context!.ofKind("filter")[0] as FakeFilter).gain.value).toBe(0);
    expect(context!.sources()).toEqual([]);
  });

  it("goes on and off during a video on the same element, at its place, volume and speed", async () => {
    renderVideo();
    await start();
    const element = video();
    element.currentTime = 42;
    element.volume = 0.6;
    const plays = play.mock.calls.length;

    choose("Full bass");
    await waitFor(() => expect(contexts).toHaveLength(1));
    expect(contexts[0]!.elementSources.map((entry) => entry.element)).toEqual([element]);
    expect(bands(contexts[0]!)[0]!.gain.targets.at(-1))
      .toMatchObject({ value: choiceGains(DEFAULT_EQUALIZER, "fullBass")[0], constant: 0.04 });

    choose("Off");
    await waitFor(() => expect(bands(contexts[0]!).every((band) => band.gain.value === 0)).toBe(true));
    expect(reachable(contexts[0]!.elementSources[0]!.node).has(contexts[0]!.destination)).toBe(true);
    choose("Night");

    expect(contexts[0]!.elementSources).toHaveLength(1);
    expect(video()).toBe(element);
    expect([element.currentTime, element.volume, element.playbackRate]).toEqual([42, 0.6, 1]);
    expect(play.mock.calls.length).toBe(plays);
    expect(HTMLMediaElement.prototype.pause).not.toHaveBeenCalled();
  });

  it("lets go of every video it leaves, over ten changes, and closes the graph with the player", async () => {
    const view = renderVideo({ equalizer: NIGHT });
    await start();
    const next = screen.getByRole("button", { name: "Next film" });
    for (let change = 0; change < 10; change += 1) {
      fireEvent.click(next);
      await start();
    }

    const sources = contexts.flatMap((context) => context.elementSources);
    expect(sources).toHaveLength(11);
    expect(new Set(sources.map((entry) => entry.element)).size).toBe(11);
    expect(sources.filter((entry) => entry.node.connections.length > 0).map((entry) => entry.element)).toEqual([video()]);
    expect(contexts.filter((context) => context.state !== "closed")).toHaveLength(1);

    view.unmount();
    expect(contexts.every((context) => context.state === "closed")).toBe(true);
    expect(sources.every((entry) => entry.node.connections.length === 0)).toBe(true);
  });

  it("plays the next video on the plain path once it is off", async () => {
    renderVideo({ equalizer: NIGHT });
    await start();
    choose("Off");
    fireEvent.click(screen.getByRole("button", { name: "Next film" }));
    await start();

    expect(contexts.flatMap((context) => context.elementSources)).toHaveLength(1);
    expect(contexts[0]!.elementSources[0]!.element).not.toBe(video());
    expect(contexts[0]!.elementSources[0]!.node.connections).toEqual([]);
    await waitFor(() => expect(contexts[0]!.state).toBe("closed"));
  });

  it("wakes a graph that slept through a pause before the video goes on", async () => {
    renderVideo({ equalizer: NIGHT });
    await start();
    fireEvent.click(screen.getAllByRole("button", { name: "Pause" })[0]!);
    await waitFor(() => expect(contexts[0]!.state).toBe("suspended"));

    const stateAtPlay: string[] = [];
    play.mockImplementation(async () => {
      stateAtPlay.push(contexts[0]!.state);
    });
    fireEvent.click(screen.getAllByRole("button", { name: "Play" })[0]!);

    await waitFor(() => expect(stateAtPlay).toEqual(["running"]));
  });

  it("keeps the bar in full screen while the choices are open", async () => {
    renderVideo();
    await start();
    await act(async () => {
      fireEvent.keyDown(document.body, { key: "f" });
    });
    const bar = () => screen.getByRole("region", { name: "Now playing" });
    expect(bar().classList.contains("is-overlay")).toBe(true);
    fireEvent.click(equalizerButton()!);
    const radio = screen.getByRole("radio", { name: "Night" });
    vi.useFakeTimers();
    fireEvent.mouseMove(document.body, { screenX: 3, screenY: 4 });

    act(() => void vi.advanceTimersByTime(20_000));
    expect(bar().classList.contains("is-hidden")).toBe(false);
    expect(radio.isConnected).toBe(true);

    fireEvent.keyDown(radio, { key: "Escape" });
    act(() => void vi.advanceTimersByTime(20_000));
    expect(screen.queryByRole("radio", { name: "Night" })).toBeNull();
    expect(bar().classList.contains("is-overlay")).toBe(true);
    expect(bar().classList.contains("is-hidden")).toBe(true);
  });
});
