// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useEffect } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { KeyBindingsProvider } from "../../preferences/KeyBindingsProvider";
import { FakeAudioContext } from "../../test/fakeAudioContext";
import {
  MediaPlaybackProvider,
  useMediaPlayback,
  type MediaPlaybackGateway,
  type VideoPlaybackRegistration,
} from "./MediaPlaybackProvider";
import type { MediaSession, MediaSessionItem } from "./types";

beforeEach(() => {
  vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => undefined);
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  window.localStorage.clear();
});

describe("MediaPlaybackProvider shortcuts", () => {
  it("routes always-live playback shortcuts through an active video session", async () => {
    const registration = videoRegistration();
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={client}>
        <KeyBindingsProvider>
          <MediaPlaybackProvider gateway={gateway()}>
            <PublishVideo registration={registration} />
          </MediaPlaybackProvider>
        </KeyBindingsProvider>
      </QueryClientProvider>,
    );

    await screen.findByText("video-session");
    fireEvent.keyDown(window, { key: " ", ctrlKey: true });
    fireEvent.keyDown(window, { key: "m", ctrlKey: true });

    expect(registration.toggle).toHaveBeenCalledOnce();
    expect(registration.toggleMute).toHaveBeenCalledOnce();
  });

  it("starts audio before attaching the optional spectrum analyser", async () => {
    const openMediaSession = vi.fn().mockResolvedValue(audioSession());
    const audioGateway = {
      ...gateway(),
      openMediaSession,
      mediaAssetUrl: vi.fn().mockReturnValue("dla-media://localhost/media-audio/0"),
    };
    const play = vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue();
    vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => undefined);
    const load = vi.mocked(HTMLMediaElement.prototype.load);
    const contexts: FakeAudioContext[] = [];
    const AudioContext = vi.fn(function AudioContextMock() {
      const context = new FakeAudioContext();
      contexts.push(context);
      return context;
    });
    vi.stubGlobal("AudioContext", AudioContext);
    vi.stubGlobal("fetch", vi.fn().mockResolvedValue({
      ok: true,
      blob: vi.fn().mockResolvedValue(new Blob(["audio"], { type: "audio/mpeg" })),
    }));
    vi.stubGlobal("URL", {
      ...URL,
      createObjectURL: vi.fn().mockReturnValue("blob:audio-track"),
      revokeObjectURL: vi.fn(),
    });
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const view = render(
      <QueryClientProvider client={client}>
        <KeyBindingsProvider>
          <MediaPlaybackProvider gateway={audioGateway}>
            <AudioHarness />
          </MediaPlaybackProvider>
        </KeyBindingsProvider>
      </QueryClientProvider>,
    );
    const audio = view.container.querySelector("audio");
    expect(audio).not.toBeNull();
    Object.defineProperty(audio, "readyState", {
      configurable: true,
      value: HTMLMediaElement.HAVE_ENOUGH_DATA,
    });
    Object.defineProperty(audio, "duration", { configurable: true, value: 60 });

    fireEvent.click(screen.getByRole("button", { name: "Open audio" }));

    await waitFor(() => expect(play).toHaveBeenCalledOnce());
    expect(load).toHaveBeenCalled();
    expect(AudioContext).not.toHaveBeenCalled();
    await waitFor(() => expect(screen.getByTestId("playing").textContent).toBe("playing"));

    fireEvent.click(screen.getByRole("button", { name: "Enable analyser" }));

    await waitFor(() => expect(contexts[0]?.elementSources.map((entry) => entry.element)).toEqual([audio]));
  });
});

describe("MediaPlaybackProvider sound room", () => {
  it("keeps the voice on the plain path and makes no graph while everything is at its default", async () => {
    const { AudioContext, play, view } = renderSoundRoom();

    fireEvent.click(screen.getByRole("button", { name: "Open audio" }));
    await waitFor(() => expect(play).toHaveBeenCalledOnce());
    await waitFor(() => expect(screen.getByTestId("playing").textContent).toBe("playing"));

    expect(AudioContext).not.toHaveBeenCalled();
    expect(view.container.querySelectorAll("audio")).toHaveLength(1);
  });

  it("plays a background sound without taking the voice into the graph", async () => {
    storeSoundRoom({ sounds: { softRain: { on: true, volume: 0.5 } } });
    const { contexts, play } = renderSoundRoom();

    fireEvent.click(screen.getByRole("button", { name: "Open audio" }));
    await waitFor(() => expect(play).toHaveBeenCalledOnce());
    await waitFor(() => expect(contexts).toHaveLength(1));

    const context = contexts[0]!;
    expect(context.elementSources).toEqual([]);
    expect(context.sources().filter((source) => source.started !== null).length).toBeGreaterThan(0);
  });

  it("takes the voice into the graph before the track starts when balance is set", async () => {
    storeSoundRoom({ balance: 0.3 });
    const { contexts, play, view } = renderSoundRoom();
    const capturedAtPlay: number[] = [];
    play.mockImplementation(async () => {
      capturedAtPlay.push(contexts[0]?.elementSources.length ?? 0);
    });

    fireEvent.click(screen.getByRole("button", { name: "Open audio" }));
    await waitFor(() => expect(play).toHaveBeenCalledOnce());

    expect(capturedAtPlay).toEqual([1]);
    expect(contexts[0]!.elementSources[0]!.element).toBe(view.container.querySelector("audio"));
  });

  it("makes no graph for an equalizer that is off, though its choice is kept", async () => {
    storeSoundRoom({ equalizer: { on: false, choice: "night", custom: null } });
    const { AudioContext, play } = renderSoundRoom();

    fireEvent.click(screen.getByRole("button", { name: "Open audio" }));
    await waitFor(() => expect(play).toHaveBeenCalledOnce());
    await waitFor(() => expect(screen.getByTestId("playing").textContent).toBe("playing"));

    expect(AudioContext).not.toHaveBeenCalled();
  });

  it("plays every track through the equalizer while it is on", async () => {
    storeSoundRoom({ equalizer: { on: true, choice: "night", custom: null } });
    const { contexts, play, view } = renderSoundRoom();
    fireEvent.click(screen.getByRole("button", { name: "Open audio" }));
    await waitFor(() => expect(play).toHaveBeenCalledOnce());
    const first = view.container.querySelector("audio");
    expect(contexts[0]!.elementSources[0]!.element).toBe(first);
    expect(contexts[0]!.ofKind("filter")).toHaveLength(11);

    fireEvent.click(screen.getByRole("button", { name: "Next" }));

    await waitFor(() => expect(play).toHaveBeenCalledTimes(2));
    expect(view.container.querySelector("audio")).toBe(first);
    expect(contexts[0]!.ofKind("filter")).toHaveLength(11);
  });

  it("gives the player a fresh element at the next track once the voice no longer needs the graph", async () => {
    storeSoundRoom({ balance: 0.3 });
    const { contexts, play, view } = renderSoundRoom();
    fireEvent.click(screen.getByRole("button", { name: "Open audio" }));
    await waitFor(() => expect(play).toHaveBeenCalledOnce());
    const first = view.container.querySelector("audio");

    fireEvent.click(screen.getByRole("button", { name: "Centre" }));
    fireEvent.click(screen.getByRole("button", { name: "Next" }));

    await waitFor(() => expect(view.container.querySelector("audio")).not.toBe(first));
    await waitFor(() => expect(play).toHaveBeenCalledTimes(2));
    expect(contexts[0]!.elementSources).toHaveLength(1);
    expect(contexts[0]!.elementSources[0]!.node.connections).toEqual([]);
    expect(view.container.querySelectorAll("audio")).toHaveLength(1);
  });

  it("keeps the same element at the next track while the voice still needs the graph", async () => {
    storeSoundRoom({ tone: -0.5 });
    const { contexts, play, view } = renderSoundRoom();
    fireEvent.click(screen.getByRole("button", { name: "Open audio" }));
    await waitFor(() => expect(play).toHaveBeenCalledOnce());
    const first = view.container.querySelector("audio");

    fireEvent.click(screen.getByRole("button", { name: "Next" }));

    await waitFor(() => expect(play).toHaveBeenCalledTimes(2));
    expect(view.container.querySelector("audio")).toBe(first);
    expect(contexts[0]!.elementSources).toHaveLength(1);
  });

  it("counts playing time, fades in the last 30 seconds and pauses at the end of a sleep timer", async () => {
    const { play, pause, view } = renderSoundRoom();
    fireEvent.click(screen.getByRole("button", { name: "Open audio" }));
    await waitFor(() => expect(play).toHaveBeenCalledOnce());
    await waitFor(() => expect(screen.getByTestId("playing").textContent).toBe("playing"));
    const audio = view.container.querySelector("audio")!;
    const pausesBefore = pause.mock.calls.length;
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval", "performance"] });

    fireEvent.click(screen.getByRole("button", { name: "Sleep 15" }));
    expect(screen.getByTestId("sleep").textContent).toBe("15|900");

    act(() => {
      vi.advanceTimersByTime(885_000);
    });
    expect(screen.getByTestId("sleep").textContent).toBe("15|15");
    expect(audio.volume).toBeCloseTo(0.5, 1);
    expect(pause.mock.calls.length).toBe(pausesBefore);

    act(() => {
      vi.advanceTimersByTime(15_250);
    });
    expect(pause.mock.calls.length).toBeGreaterThan(pausesBefore);
    expect(audio.volume).toBe(0);
    expect(screen.getByTestId("playing").textContent).toBe("paused");
    expect(screen.getByTestId("sleep").textContent).toBe("off|none");
  });

  it("pauses at the end of the track for the end-of-track timer instead of going on", async () => {
    const { play, view } = renderSoundRoom();
    fireEvent.click(screen.getByRole("button", { name: "Open audio" }));
    await waitFor(() => expect(play).toHaveBeenCalledOnce());
    fireEvent.click(screen.getByRole("button", { name: "Sleep end" }));

    fireEvent.ended(view.container.querySelector("audio")!);

    await waitFor(() => expect(screen.getByTestId("ordinal").textContent).toBe("1"));
    expect(screen.getByTestId("sleep").textContent).toBe("off|none");
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(play).toHaveBeenCalledOnce();
  });
});

function storeSoundRoom(settings: Record<string, unknown>) {
  window.localStorage.setItem("dla.library.audio-sound-room", JSON.stringify(settings));
}

function renderSoundRoom() {
  const session = audioSession();
  const second: MediaSessionItem = { ...session.items[0]!, ordinal: 1, relativePath: "mp3/second.mp3", trackNumber: 2 };
  const twoTracks: MediaSession = { ...session, items: [...session.items, second] };
  const audioGateway = {
    ...gateway(),
    openMediaSession: vi.fn().mockResolvedValue(twoTracks),
    updateMediaProgress: vi.fn().mockResolvedValue(twoTracks),
    mediaAssetUrl: vi.fn((sessionId: string, ordinal: number) => `dla-media://localhost/${sessionId}/${ordinal}`),
  };
  const play = vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue();
  const pause = vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => undefined);
  vi.spyOn(HTMLMediaElement.prototype, "readyState", "get").mockReturnValue(HTMLMediaElement.HAVE_ENOUGH_DATA);
  vi.spyOn(HTMLMediaElement.prototype, "duration", "get").mockReturnValue(60);
  const contexts: FakeAudioContext[] = [];
  const AudioContext = vi.fn(function AudioContextMock() {
    const context = new FakeAudioContext();
    contexts.push(context);
    return context;
  });
  vi.stubGlobal("AudioContext", AudioContext);
  vi.stubGlobal("fetch", vi.fn().mockResolvedValue({
    ok: true,
    blob: vi.fn().mockResolvedValue(new Blob(["audio"], { type: "audio/mpeg" })),
  }));
  let blobs = 0;
  vi.stubGlobal("URL", {
    ...URL,
    createObjectURL: vi.fn(() => {
      blobs += 1;
      return `blob:audio-track-${blobs}`;
    }),
    revokeObjectURL: vi.fn(),
  });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const view = render(
    <QueryClientProvider client={client}>
      <KeyBindingsProvider>
        <MediaPlaybackProvider gateway={audioGateway}>
          <SoundRoomHarness />
        </MediaPlaybackProvider>
      </KeyBindingsProvider>
    </QueryClientProvider>,
  );
  return { AudioContext, contexts, play, pause, view };
}

function SoundRoomHarness() {
  const playback = useMediaPlayback();
  const room = playback.soundRoom;
  return (
    <>
      <button type="button" onClick={() => void playback.openWork("installation-audio")}>Open audio</button>
      <button type="button" onClick={() => playback.step(1)}>Next</button>
      <button type="button" onClick={() => room.setBalance(0)}>Centre</button>
      <button type="button" onClick={() => room.setSleepTimer(15)}>Sleep 15</button>
      <button type="button" onClick={() => room.setSleepTimer("endOfTrack")}>Sleep end</button>
      <span data-testid="playing">{playback.playing ? "playing" : "paused"}</span>
      <span data-testid="ordinal">{playback.item?.ordinal ?? "none"}</span>
      <span data-testid="sleep">{`${room.sleepTimer}|${room.sleepRemainingSeconds ?? "none"}`}</span>
    </>
  );
}

function AudioHarness() {
  const playback = useMediaPlayback();
  return (
    <>
      <button type="button" onClick={() => void playback.openWork("installation-audio")}>Open audio</button>
      <button type="button" onClick={() => void playback.enableAnalyser()}>Enable analyser</button>
      <span data-testid="playing">{playback.playing ? "playing" : "paused"}</span>
    </>
  );
}

function PublishVideo({ registration }: { registration: VideoPlaybackRegistration }) {
  const playback = useMediaPlayback();
  useEffect(() => {
    playback.publishVideoPlayback(registration);
    return () => playback.releaseVideoPlayback(registration.session.id);
  }, [playback.publishVideoPlayback, playback.releaseVideoPlayback, registration]);
  return <span>{playback.session?.id ?? "no-session"}</span>;
}

function gateway(): MediaPlaybackGateway {
  return {
    openMediaSession: vi.fn(),
    openPersonalizedVoiceQueue: vi.fn(),
    closeMediaSession: vi.fn(),
    updateMediaProgress: vi.fn(),
    updateMediaQueueSettings: vi.fn(),
    mediaAssetUrl: vi.fn().mockReturnValue(""),
  };
}

function videoRegistration(): VideoPlaybackRegistration {
  const item: MediaSessionItem = {
    ordinal: 0,
    installationId: "installation-1",
    workCode: "RJ00000001",
    relativePath: "movie.mp4",
    mediaType: "video",
    sizeBytes: 1024,
    discNumber: null,
    trackNumber: null,
    bonus: false,
  };
  const session: MediaSession = {
    id: "video-session",
    kind: "work",
    installationId: "installation-1",
    action: "play_video",
    status: "active",
    repeatMode: "off",
    shuffle: false,
    items: [item],
    progress: {
      itemOrdinal: 0,
      positionMs: 0,
      durationMs: 60_000,
      completed: false,
      updatedAt: "2026-08-20T00:00:00Z",
    },
    openedAt: "2026-08-20T00:00:00Z",
    updatedAt: "2026-08-20T00:00:00Z",
    endedAt: null,
    error: null,
  };
  return {
    session,
    item,
    items: [item],
    playing: true,
    positionSeconds: 0,
    durationSeconds: 60,
    volume: 0.6,
    loading: false,
    error: "",
    failure: null,
    fit: "contain",
    ambient: true,
    fullscreen: false,
    subtitles: [],
    subtitleTrack: null,
    subtitleError: false,
    subtitleStyle: { size: 1, color: "white", opacity: 1, background: 0.75 },
    controlsVisible: true,
    toggle: vi.fn(),
    seek: vi.fn(),
    skip: vi.fn(),
    selectOrdinal: vi.fn(),
    step: vi.fn(),
    setVolume: vi.fn(),
    toggleMute: vi.fn(),
    setRepeatMode: vi.fn(),
    setShuffle: vi.fn(),
    setFit: vi.fn(),
    setAmbient: vi.fn(),
    toggleFullscreen: vi.fn(),
    setSubtitle: vi.fn(),
    setSubtitleStyle: vi.fn(),
    setPlaybackRate: vi.fn(),
    canEqualize: true,
    canPictureInPicture: true,
    togglePictureInPicture: vi.fn(),
    bufferedSeconds: 0,
    close: vi.fn(),
  };
}

function audioSession(): MediaSession {
  const item: MediaSessionItem = {
    ordinal: 0,
    installationId: "installation-audio",
    workCode: "RJ00000110",
    relativePath: "mp3/track.mp3",
    mediaType: "audio",
    sizeBytes: 1024,
    discNumber: null,
    trackNumber: 1,
    bonus: false,
  };
  return {
    id: "media-audio",
    kind: "work",
    installationId: "installation-audio",
    action: "play_audio",
    status: "active",
    repeatMode: "off",
    shuffle: false,
    items: [item],
    progress: {
      itemOrdinal: 0,
      positionMs: 0,
      durationMs: null,
      completed: false,
      updatedAt: "2026-08-25T00:00:00Z",
    },
    openedAt: "2026-08-25T00:00:00Z",
    updatedAt: "2026-08-25T00:00:00Z",
    endedAt: null,
    error: null,
  };
}
