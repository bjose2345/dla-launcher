// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useEffect } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { KeyBindingsProvider } from "../../preferences/KeyBindingsProvider";
import { PresentationProvider } from "../../preferences/PresentationProvider";
import { FakeAudioContext } from "../../test/fakeAudioContext";
import { PATIENCE_MS } from "../../test/patience";
import { AudioPlayerStateProvider } from "./AudioPlayerState";
import { MediaDock } from "./MediaDock";
import {
  MediaPlaybackProvider,
  useMediaPlayback,
  type MediaPlaybackGateway,
  type VideoPlaybackRegistration,
} from "./MediaPlaybackProvider";
import type { MiniPlayerHost } from "./miniPlayer";
import { MiniPlayerProvider } from "./MiniPlayerProvider";
import type { LibraryGateway, MediaSession, MediaSessionItem } from "./types";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  window.localStorage.clear();
});

describe("MediaDock progress bar", () => {
  it("seeks once on release for a click, through the blur a press can cause", () => {
    const registration = videoRegistration();
    renderDock(registration);
    const rail = screen.getByLabelText("Playback position") as HTMLInputElement;

    fireEvent.pointerDown(rail);
    fireEvent.input(rail, { target: { value: "30" } });
    fireEvent.blur(rail);

    expect(registration.seek).not.toHaveBeenCalled();
    expect(rail.value).toBe("30");

    fireEvent.pointerUp(rail);
    fireEvent.keyUp(rail, { key: "ArrowRight" });

    expect(registration.seek).toHaveBeenCalledTimes(1);
    expect(registration.seek).toHaveBeenCalledWith(30);
    // The player still reports the old position for a moment; the bar holds.
    expect(rail.value).toBe("30");
  });

  it("previews while dragging and lands on release", () => {
    const registration = videoRegistration();
    renderDock(registration);
    const rail = screen.getByLabelText("Playback position") as HTMLInputElement;

    fireEvent.pointerDown(rail);
    fireEvent.pointerMove(rail);
    fireEvent.input(rail, { target: { value: "20" } });
    fireEvent.input(rail, { target: { value: "25" } });
    fireEvent.pointerUp(rail);

    expect(registration.seek.mock.calls).toEqual([[20, false], [25, false], [25]]);
  });

  it("commits a keyboard step on key release", () => {
    const registration = videoRegistration();
    renderDock(registration);
    const rail = screen.getByLabelText("Playback position") as HTMLInputElement;

    fireEvent.input(rail, { target: { value: "0.1" } });
    fireEvent.keyUp(rail, { key: "ArrowRight" });

    expect(registration.seek.mock.calls).toEqual([[0.1]]);
  });
});

describe("MediaDock in fullscreen", () => {
  it("mutes from the volume icon and offers to unmute when silent", () => {
    const registration = videoRegistration();
    renderDock(registration);

    fireEvent.click(screen.getByRole("button", { name: "Mute" }));
    expect(registration.toggleMute).toHaveBeenCalledOnce();

    cleanup();
    const silent = { ...videoRegistration(), volume: 0 };
    renderDock(silent);
    fireEvent.click(screen.getByRole("button", { name: "Unmute" }));
    expect(silent.toggleMute).toHaveBeenCalledOnce();
  });

  it("lies over the picture and leaves with the player's controls", () => {
    const registration = videoRegistration();
    registration.fullscreen = true;
    registration.controlsVisible = false;
    renderDock(registration);

    const dock = screen.getByRole("region", { name: "Now playing" });
    expect(dock.classList.contains("is-overlay")).toBe(true);
    expect(dock.classList.contains("is-hidden")).toBe(true);
  });
});

describe("MediaDock places", () => {
  const TRANSPORT = ["Shuffle", "Previous", "Back 15 seconds", "Play", "Forward 15 seconds", "Next", "Repeat off"];

  it("has the same places in the same order for audio and for video", async () => {
    vi.stubGlobal("AudioContext", FakeAudioContext);
    renderDock({ ...videoRegistration(3), canEqualize: true, canPictureInPicture: true });
    expect(names(".media-dock-transport")).toEqual(TRANSPORT);
    expect(names(".media-dock-actions")).toEqual([
      "Equalizer: Off", "More options", "Mute", "Full screen", "Picture in picture", "Close player",
    ]);
    expect(enabled(".media-dock-transport")).toEqual(TRANSPORT.filter((name) => name !== "Previous"));

    cleanup();
    await renderAudioDock({ items: 3, mini: true });
    expect(names(".media-dock-transport")).toEqual(TRANSPORT);
    expect(names(".media-dock-actions")).toEqual([
      "Equalizer: Off", "More options", "Mute", "Full screen", "Mini player", "Close player",
    ]);
  });

  it("disables in its place what applies but not now", async () => {
    await renderAudioDock({ items: 1 });

    expect(button("Shuffle").disabled).toBe(true);
    expect(button("Previous").disabled).toBe(true);
    expect(button("Next").disabled).toBe(true);
    expect(button("Repeat off").disabled).toBe(false);
    // Full screen belongs to the audio page, which is not the page shown.
    expect(button("Full screen").disabled).toBe(true);
    expect(button("Full screen").title).toBe("Full screen");
  });

  it("leaves out what can never apply to the kind or the system", async () => {
    renderDock(videoRegistration(3));
    expect(names(".media-dock-actions")).toEqual(["More options", "Mute", "Full screen", "Close player"]);

    cleanup();
    await renderAudioDock({ items: 3 });
    expect(screen.queryByRole("button", { name: "Mini player" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Picture in picture" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Subtitles" })).toBeNull();
  });

  it("puts the subtitles first, so that the others stay where they are", () => {
    const registration = videoRegistration(3);
    registration.subtitles = [{ index: 0, label: "ENG", language: "en", format: "sub_rip" }];
    renderDock(registration);

    expect(names(".media-dock-actions")).toEqual(["Subtitles", "More options", "Mute", "Full screen", "Close player"]);
  });

  it("marks audio with a note and video with a camera", async () => {
    renderDock(videoRegistration());
    expect(document.querySelector(".media-dock-art .lucide-video")).not.toBeNull();

    cleanup();
    await renderAudioDock({ items: 1 });
    expect(document.querySelector(".media-dock-art svg")?.getAttribute("class")).toContain("music");
    expect(document.querySelector(".media-dock-art .lucide-play")).toBeNull();
  });

  it("shuffles, repeats and opens picture in picture from a video's row, not from its menu", () => {
    const registration = { ...videoRegistration(3), canPictureInPicture: true };
    renderDock(registration);

    fireEvent.click(button("Shuffle"));
    fireEvent.click(button("Repeat off"));
    fireEvent.click(button("Picture in picture"));
    expect(registration.setShuffle).toHaveBeenCalledWith(true);
    expect(registration.setRepeatMode).toHaveBeenCalledWith("all");
    expect(registration.togglePictureInPicture).toHaveBeenCalledOnce();

    fireEvent.click(button("More options"));
    expect(screen.queryByRole("menuitem", { name: /^Repeat/ })).toBeNull();
    expect(screen.queryByRole("menuitem", { name: "Picture in picture" })).toBeNull();
  });
});

describe("MediaDock video menu", () => {
  it("has the equalizer between the subtitles and the other options for a video in the page", () => {
    const registration = { ...videoRegistration(), canEqualize: true };
    registration.subtitles = [{ index: 0, label: "ENG", language: "en", format: "sub_rip" }];
    vi.stubGlobal("AudioContext", FakeAudioContext);
    renderDock(registration);

    const actions = [...document.querySelectorAll(".media-dock-actions .media-dock-menu > button")];
    expect(actions.map((button) => button.getAttribute("aria-label")))
      .toEqual(["Subtitles", "Equalizer: Off", "More options"]);
    fireEvent.click(screen.getByRole("button", { name: "Equalizer: Off" }));
    fireEvent.click(screen.getByRole("radio", { name: "Clear voice" }));

    expect(screen.getByRole("button", { name: "Equalizer: Clear voice" }).classList.contains("is-active")).toBe(true);
    expect(JSON.parse(window.localStorage.getItem("dla.library.audio-sound-room") ?? "{}").equalizer)
      .toEqual({ on: true, choice: "clearVoice", custom: null });
  });

  it("has no equalizer for a video whose sound the page does not play", () => {
    renderDock(videoRegistration());

    expect(screen.getByRole("button", { name: "More options" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Equalizer/ })).toBeNull();
  });

  it("offers fit or fill, and full screen apart from them", () => {
    const registration = videoRegistration();
    renderDock(registration);

    fireEvent.click(screen.getByRole("button", { name: "More options" }));

    fireEvent.click(screen.getByRole("menuitem", { name: "Video fit, Fit video" }));
    expect(screen.getByRole("menuitemradio", { name: "Fit video" }).getAttribute("aria-checked")).toBe("true");
    expect(screen.queryByRole("menuitemradio", { name: "Original size" })).toBeNull();
    fireEvent.click(screen.getByRole("menuitemradio", { name: "Fill video" }));
    expect(registration.setFit).toHaveBeenCalledWith("cover");

    fireEvent.click(screen.getByRole("button", { name: "More options" }));
    // The glow switches in place and keeps the menu open.
    fireEvent.click(screen.getByRole("menuitemcheckbox", { name: "Ambient glow" }));
    expect(registration.setAmbient).toHaveBeenCalledWith(false);
    fireEvent.click(screen.getByRole("menuitem", { name: "Full screen" }));
    expect(registration.toggleFullscreen).toHaveBeenCalledOnce();
  });
});

describe("MediaDock subtitle style", () => {
  it("sets each part of the style from the subtitles menu, which stays open", () => {
    const registration = videoRegistration();
    registration.subtitles = [{ index: 0, label: "ENG", language: "en", format: "sub_rip" }];
    renderDock(registration);

    fireEvent.click(screen.getByRole("button", { name: "Subtitles" }));
    expect(screen.getByRole("menuitem", { name: "Size, 100%" })).toBeTruthy();
    expect(screen.getByRole("menuitem", { name: "Color, White" })).toBeTruthy();

    fireEvent.click(screen.getByRole("menuitem", { name: "Size, 100%" }));
    expect(screen.queryByRole("menuitem", { name: "Color, White" })).toBeNull();
    fireEvent.click(screen.getByRole("menuitemradio", { name: "150%" }));

    // Back on the list, with the menu still open for the next setting.
    expect(screen.getByRole("menu", { name: "Subtitles" })).toBeTruthy();
    fireEvent.click(screen.getByRole("menuitem", { name: "Background, 75%" }));
    fireEvent.click(screen.getByRole("menuitemradio", { name: "None" }));

    expect(registration.setSubtitleStyle.mock.calls).toEqual([
      [{ size: 1.5, color: "white", opacity: 1, background: 0.75 }],
      [{ size: 1, color: "white", opacity: 1, background: 0 }],
    ]);
    expect(screen.getByRole("menu", { name: "Subtitles" })).toBeTruthy();
  });
});

describe("MediaDock way back to the player", () => {
  it("opens the player page from the cover and title on any other page", () => {
    const onOpenPlayer = vi.fn();
    renderDock(videoRegistration(), { shownPlayer: "installation-2", onOpenPlayer });

    fireEvent.click(screen.getByTitle("Open player"));

    expect(onOpenPlayer).toHaveBeenCalledWith("installation-1");
    expect(screen.getByTitle("Open player").textContent).toContain("movie.mp4");
    expect(screen.queryByRole("button", { name: "Open full player" })).toBeNull();
  });

  it("shows the cover and title as they are on the player page itself", () => {
    renderDock(videoRegistration(), { shownPlayer: "installation-1" });

    expect(screen.queryByTitle("Open player")).toBeNull();
    expect(screen.getByTitle("movie.mp4").closest("button")).toBeNull();
    expect(screen.queryByRole("button", { name: "Open full player" })).toBeNull();
  });
});

describe("MediaDock volume", () => {
  it("turns the volume with the wheel over the control and keeps the page still", () => {
    const registration = videoRegistration();
    renderDock(registration);
    const slider = screen.getByRole("slider", { name: /volume/i });

    const scrolled = fireEvent.wheel(slider, { deltaY: -100 });
    fireEvent.wheel(slider, { deltaY: 100 });

    expect(scrolled).toBe(false);
    expect(registration.setVolume).toHaveBeenCalledTimes(2);
    expect(vi.mocked(registration.setVolume).mock.calls[0]?.[0]).toBeCloseTo(0.65);
    expect(vi.mocked(registration.setVolume).mock.calls[1]?.[0]).toBeCloseTo(0.55);
  });
});

function renderDock(
  registration: VideoPlaybackRegistration,
  { shownPlayer = null, onOpenPlayer = () => undefined }: {
    shownPlayer?: string | null;
    onOpenPlayer?: (installationId: string) => void;
  } = {},
) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <PresentationProvider>
        <KeyBindingsProvider>
          <MediaPlaybackProvider gateway={gateway()}>
            <PublishVideo registration={registration} />
            <MediaDock shownPlayer={shownPlayer} onOpenPlayer={onOpenPlayer} />
          </MediaPlaybackProvider>
        </KeyBindingsProvider>
      </PresentationProvider>
    </QueryClientProvider>,
  );
}

const buttonsIn = (part: string) => [...document.querySelectorAll<HTMLButtonElement>(`${part} button`)];
const names = (part: string) => buttonsIn(part).map((each) => each.getAttribute("aria-label"));
const enabled = (part: string) => buttonsIn(part).filter((each) => !each.disabled).map((each) => each.getAttribute("aria-label"));
const button = (name: string) => screen.getByRole<HTMLButtonElement>("button", { name });

async function renderAudioDock({ items, mini = false }: { items: number; mini?: boolean }) {
  const { session } = videoRegistration(items);
  const audio: MediaSession = {
    ...session,
    action: "play_audio",
    items: session.items.map((each) => ({ ...each, mediaType: "audio", relativePath: `track-${each.ordinal}.mp3` })),
  };
  const library = {
    ...gateway(),
    openMediaSession: vi.fn().mockResolvedValue(audio),
    readAudioSubtitles: vi.fn().mockResolvedValue({ tracks: [] }),
    readInstallation: vi.fn().mockRejectedValue("not found"),
    readOwnWorkDetails: vi.fn().mockResolvedValue(null),
  } as unknown as LibraryGateway;
  const host: MiniPlayerHost = {
    readMiniPlayer: vi.fn(async () => ({ available: true, running: false })),
    showMiniPlayer: vi.fn(async () => ({ available: true, running: true })),
    hideMiniPlayer: vi.fn(async () => undefined),
    sendMiniPlayerTrack: vi.fn(async () => undefined),
    sendMiniPlayer: vi.fn(),
    watchMinimized: vi.fn(),
    subscribeMiniPlayer: vi.fn(() => () => undefined),
  };
  vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue();
  vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => undefined);
  vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => undefined);
  vi.stubGlobal("AudioContext", FakeAudioContext);
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <PresentationProvider>
        <KeyBindingsProvider>
          <MediaPlaybackProvider gateway={library}>
            <AudioPlayerStateProvider gateway={library}>
              <MiniPlayerProvider host={mini ? host : undefined} gateway={library}>
                <OpenAudio />
                <MediaDock shownPlayer={null} onOpenPlayer={() => undefined} />
              </MiniPlayerProvider>
            </AudioPlayerStateProvider>
          </MediaPlaybackProvider>
        </KeyBindingsProvider>
      </PresentationProvider>
    </QueryClientProvider>,
  );
  await screen.findByRole("region", { name: "Now playing" }, { timeout: PATIENCE_MS });
  if (mini) await screen.findByRole("button", { name: "Mini player" }, { timeout: PATIENCE_MS });
  await act(async () => undefined);
}

function OpenAudio() {
  const { openWork } = useMediaPlayback();
  useEffect(() => {
    void openWork("installation-1");
  }, [openWork]);
  return null;
}

function PublishVideo({ registration }: { registration: VideoPlaybackRegistration }) {
  const playback = useMediaPlayback();
  useEffect(() => {
    playback.publishVideoPlayback(registration);
    return () => playback.releaseVideoPlayback(registration.session.id);
  }, [playback.publishVideoPlayback, playback.releaseVideoPlayback, registration]);
  return null;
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

function videoRegistration(count = 1) {
  const seek = vi.fn<VideoPlaybackRegistration["seek"]>();
  const setSubtitleStyle = vi.fn<VideoPlaybackRegistration["setSubtitleStyle"]>();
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
  const items = Array.from({ length: count }, (_, ordinal) => ({ ...item, ordinal }));
  const session: MediaSession = {
    id: "video-session",
    kind: "work",
    installationId: "installation-1",
    action: "play_video",
    status: "active",
    repeatMode: "off",
    shuffle: false,
    items,
    progress: { itemOrdinal: 0, positionMs: 0, durationMs: 60_000, completed: false, updatedAt: "2026-11-01T00:00:00Z" },
    openedAt: "2026-11-01T00:00:00Z",
    updatedAt: "2026-11-01T00:00:00Z",
    endedAt: null,
    error: null,
  };
  const registration: VideoPlaybackRegistration & { seek: typeof seek; setSubtitleStyle: typeof setSubtitleStyle } = {
    session,
    item,
    items,
    playing: false,
    positionSeconds: 10,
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
    seek,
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
    setSubtitleStyle,
    setPlaybackRate: vi.fn(),
    canEqualize: false,
    canPictureInPicture: false,
    togglePictureInPicture: vi.fn(),
    bufferedSeconds: 0,
    close: vi.fn(),
  };
  return registration;
}
