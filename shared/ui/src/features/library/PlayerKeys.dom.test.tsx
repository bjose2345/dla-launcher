// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { KeyBindingsProvider } from "../../preferences/KeyBindingsProvider";
import { PresentationProvider } from "../../preferences/PresentationProvider";
import { clickWithPointer as click } from "../../test/clickWithPointer";
import { fakeMediaSessions, playTo } from "../../test/fakeMediaSessions";
import { FakeAudioContext } from "../../test/fakeAudioContext";
import { PATIENCE_MS } from "../../test/patience";
import { AudioPlayerStateProvider } from "./AudioPlayerState";
import { MediaDock } from "./MediaDock";
import { MediaPlaybackProvider, useMediaPlayback } from "./MediaPlaybackProvider";
import { MediaSessionPage } from "./MediaSessionPage";
import { ReaderProvider } from "./ReaderProvider";
import type { LibraryGateway, MediaSession, NativeVideoState } from "./types";

const STORED_KEYS = "dla-launcher:key-bindings:v1";

beforeEach(() => {
  vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue();
  vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => undefined);
  vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => undefined);
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  vi.stubGlobal("AudioContext", FakeAudioContext);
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

describe.each(["audio", "video", "native video"] as const)("the keys of the %s player", (kind) => {
  it("play and pause with Space and K", async () => {
    const { playing } = await open(kind);
    for (const key of [" ", "k", "K"]) {
      const before = playing();
      await press(key);
      await waitFor(() => expect(playing()).toBe(!before), { timeout: PATIENCE_MS });
    }
  });

  it("acts once for a key held down, and goes on with volume and seeking", async () => {
    const { playing } = await open(kind);
    const before = playing();
    await press(" ");
    await press(" ", { repeat: true });
    await press(" ", { repeat: true });
    expect(playing()).toBe(!before);

    await press("ArrowDown");
    await press("ArrowDown", { repeat: true });
    expect(playback!.volume).toBeCloseTo(0.9);
  });

  it.each([
    ["ArrowLeft", 15], ["j", 15], ["ArrowRight", 45], ["l", 45], ["0", 0], ["3", 18], ["9", 54],
  ])("seeks with %s to %d s from the half of a minute", async (key, to) => {
    await open(kind);
    await press(key);
    expect(playback!.positionSeconds).toBeCloseTo(to);
  });

  it("turns the volume in steps of five, and mutes and brings back the same volume, by key and by button", async () => {
    await open(kind);
    await press("ArrowDown");
    await press("ArrowDown", { ctrlKey: true });
    await press("ArrowDown");
    await press("ArrowUp");
    expect(playback!.volume).toBeCloseTo(0.9);
    const slider = screen.getByRole<HTMLInputElement>("slider", { name: "Volume" });
    expect(Number(slider.value)).toBeCloseTo(0.9);

    await press("m");
    expect(playback!.volume).toBe(0);
    fireEvent.click(button("Unmute"));
    expect(playback!.volume).toBeCloseTo(0.9);
    fireEvent.click(button("Mute"));
    await press("m");
    expect(playback!.volume).toBeCloseTo(0.9);
    await press("m", { ctrlKey: true });
    await press("ArrowUp");
    expect(playback!.volume).toBeCloseTo(0.05);
  });

  it("steps with N and P, and with Ctrl and an arrow", async () => {
    await open(kind);
    for (const [key, init, ordinal] of [
      ["n", {}, 1], ["ArrowRight", { ctrlKey: true }, 2], ["p", {}, 1], ["ArrowLeft", { ctrlKey: true }, 0],
    ] as const) {
      await press(key, init);
      await waitFor(() => expect(playback!.item?.ordinal).toBe(ordinal), { timeout: PATIENCE_MS });
    }
  });

  it("shuffles with R and changes Repeat with Shift+L, as the bar's buttons do", async () => {
    const { sessions } = await open(kind);
    await press("r");
    await waitFor(() => expect(sessions.latest().shuffle).toBe(true), { timeout: PATIENCE_MS });
    for (const mode of ["all", "one", "off"]) {
      await press("L", { shiftKey: true });
      await waitFor(() => expect(playback!.session?.repeatMode).toBe(mode), { timeout: PATIENCE_MS });
    }
  });

  it("changes the speed one step at a time and back to normal", async () => {
    await open(kind);
    const speeds: number[] = [];
    for (const key of ["+", "]", "+", "+", "=", "-", "[", "-", "Backspace"]) {
      await press(key);
      speeds.push(playback!.playbackRate);
    }
    expect(speeds).toEqual([1.25, 1.5, 2, 2, 1, 0.75, 0.5, 0.5, 1]);
  });

  it("goes through the subtitles with C and V", async () => {
    const { subtitles } = await open(kind);
    const first = subtitles();
    await press("c");
    await waitFor(() => expect(subtitles()).not.toBe(first), { timeout: PATIENCE_MS });
    const second = subtitles();
    await press("v");
    await waitFor(() => expect(subtitles()).not.toBe(second), { timeout: PATIENCE_MS });
  });

  it("goes full screen with F and leaves with Escape", async () => {
    await open(kind);
    const isFull = () => document.querySelector("main.is-fullscreen") !== null;
    await press("f");
    await waitFor(() => expect(isFull()).toBe(true), { timeout: PATIENCE_MS });
    await press("Escape");
    await waitFor(() => expect(isFull()).toBe(false), { timeout: PATIENCE_MS });
  });

  it("work right after any button or slider of the bar is pressed with the pointer", async () => {
    await open(kind);
    const controls = [...document.querySelectorAll<HTMLElement>(".media-dock button:not(:disabled), .media-dock input:not(:disabled)")]
      .filter((control) => !control.classList.contains("media-dock-close"));
    expect(controls.length).toBeGreaterThan(9);
    for (const control of controls) {
      await click(control);
      expect(document.activeElement, control.getAttribute("aria-label") ?? "").toBe(document.body);
      await press("Escape");
      expect(document.activeElement, control.getAttribute("aria-label") ?? "").toBe(document.body);
    }

    await act(async () => playback!.selectOrdinal(0));
    await waitFor(() => expect(playback!.item?.ordinal).toBe(0), { timeout: PATIENCE_MS });
    await click(button("Mute", "Unmute"));
    await press("ArrowRight", { ctrlKey: true });
    await waitFor(() => expect(playback!.item?.ordinal).not.toBe(0), { timeout: PATIENCE_MS });
  });

  it("work right after a choice in the bar's menu, and while the menu is open", async () => {
    await open(kind);
    await click(button("More options"));
    await press("ArrowDown");
    expect(playback!.volume).toBeCloseTo(0.95);
    await click(screen.getByRole("menuitem", { name: /Playback speed/ }));
    await click(screen.getByRole("menuitemradio", { name: "1.5×" }));
    expect(playback!.playbackRate).toBe(1.5);
    await press("ArrowDown");
    expect(playback!.volume).toBeCloseTo(0.9);
  });

  it("leaves a control reached with the keyboard its own keys, and gives a menu's button the focus back", async () => {
    const { playing } = await open(kind);
    const before = playing();
    const shuffle = button("Shuffle");
    shuffle.focus();
    await press(" ");
    await press("ArrowDown");
    fireEvent.click(shuffle);
    expect(document.activeElement).toBe(shuffle);
    expect(playing()).toBe(before);
    expect(playback!.volume).toBe(1);

    const more = button("More options");
    more.focus();
    fireEvent.click(more);
    expect(document.activeElement?.getAttribute("role")).toMatch(/^menuitem/);
    await press("Escape");
    expect(document.activeElement).toBe(more);
  });

  it("leaves a text field and a dialog in front alone", async () => {
    const { playing } = await open(kind);
    const field = document.createElement("textarea");
    const dialog = document.createElement("div");
    dialog.setAttribute("aria-modal", "true");
    dialog.tabIndex = -1;
    document.body.append(field, dialog);
    const before = playing();
    for (const target of [field, dialog]) {
      target.focus();
      for (const key of [" ", "k", "m", "n", "r", "ArrowUp", "ArrowDown", "ArrowLeft", "5", "+", "f"]) await press(key);
    }
    field.remove();
    dialog.remove();
    expect(playing()).toBe(before);
    expect(playback).toMatchObject({ volume: 1, playbackRate: 1, positionSeconds: 30, item: { ordinal: 0 } });
    expect(playback!.session?.shuffle).toBe(false);
  });

  it("keeps a key the listener chose: it wins over a new default, which stays on its second key", async () => {
    const scope = kind === "audio" ? "audio" : "video";
    window.localStorage.setItem(STORED_KEYS, JSON.stringify({ [`${scope}Fullscreen`]: ["arrowright", "5"] }));
    await open(kind);

    await press("ArrowRight");
    await waitFor(() => expect(document.querySelector("main.is-fullscreen")).toBeTruthy(), { timeout: PATIENCE_MS });
    await press("5");
    await waitFor(() => expect(document.querySelector("main.is-fullscreen")).toBeNull(), { timeout: PATIENCE_MS });
    expect(playback!.positionSeconds).toBe(30);
    await press("l");
    expect(playback!.positionSeconds).toBe(45);
    await press("f");
    expect(document.querySelector("main.is-fullscreen")).toBeNull();
  });
});

describe("the audio page's own controls", () => {
  it("give the keys back after a press with the pointer: a tab, and a track that just started", async () => {
    const { playing } = await open("audio");
    await click(screen.getByRole("tab", { name: "Sound room" }));
    await press("ArrowRight");
    expect(playback!.positionSeconds).toBe(45);
    await click(screen.getByRole("tab", { name: /^Tracks/ }));

    await click(await screen.findByRole("button", { name: /made-up-1/ }, { timeout: PATIENCE_MS }));
    await waitFor(() => expect(playback!.item?.ordinal).toBe(1), { timeout: PATIENCE_MS });
    expect(document.activeElement).toBe(document.body);
    const before = playing();
    await press(" ");
    expect(playing()).toBe(!before);
    expect(playback!.item?.ordinal).toBe(1);
  });
});

describe("the pictures behind the audio player", () => {
  it("turn with Page Up and Page Down while the drawer is away, and the arrows go on seeking", async () => {
    await open("audio");
    const current = () => document.querySelector(".audio-player-picture.is-framed .is-current img:not(.is-full)")?.getAttribute("src");
    await press("t");
    await screen.findByRole("button", { name: "Next picture" }, { timeout: PATIENCE_MS });
    const cover = current();

    await press("PageDown");
    await waitFor(() => expect(current()).toContain("a.png"), { timeout: PATIENCE_MS });
    await press("ArrowRight");
    expect(current()).toContain("a.png");
    expect(playback!.positionSeconds).toBe(45);
    await press("PageUp");
    await waitFor(() => expect(current()).toBe(cover), { timeout: PATIENCE_MS });
  });
});

type Kind = "audio" | "video" | "native video";

let playback: ReturnType<typeof useMediaPlayback> | null = null;

function ReadPlayback() {
  playback = useMediaPlayback();
  return null;
}

function button(...names: string[]) {
  return screen.getByRole<HTMLButtonElement>("button", { name: (name) => names.includes(name) });
}

/** A key goes to what has the focus. */
function press(key: string, init: KeyboardEventInit = {}) {
  return act(async () => {
    fireEvent.keyDown(document.activeElement ?? document.body, { key, ...init });
  });
}

async function open(kind: Kind) {
  const video = kind !== "audio";
  const sessions = fakeMediaSessions(session(video ? "play_video" : "play_audio"));
  const surface: { listener?: (state: NativeVideoState) => void } = {};
  const control = vi.fn().mockResolvedValue(undefined);
  const subtitles = [
    { index: 0, label: "Japanese", language: "ja", format: "web_vtt" },
    { index: 1, label: "English", language: "en", format: "web_vtt" },
  ];
  const gateway = {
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
    listInstallationImages: vi.fn().mockResolvedValue([{ relativePath: "a.png", sizeBytes: 1 }, { relativePath: "b.png", sizeBytes: 1 }]),
    installationImageUrl: vi.fn((_id: string, path: string) => `dla-media://localhost/${path}?thumbnail`),
    installationPictureUrl: vi.fn((_id: string, path: string) => `dla-media://localhost/${path}`),
    readAudioWaveform: vi.fn().mockResolvedValue({ peaks: [0.2, 0.6], durationMs: 60_000 }),
    readAudioSubtitles: vi.fn().mockResolvedValue({
      tracks: [{ language: "ja", cues: [{ startMs: 0, endMs: 60_000, text: "Line" }] }],
    }),
    readVideoSubtitles: vi.fn().mockResolvedValue(subtitles),
    readOwnWorkDetails: vi.fn().mockResolvedValue(null),
    enterWindowFullscreen: vi.fn(async () => async () => undefined),
    ...(kind === "native video" ? {
      openNativeVideo: vi.fn(async (request: { ordinal: number }) => ({ surfaceId: `surface-${request.ordinal}`, subtitles })),
      updateNativeVideoViewport: vi.fn().mockResolvedValue(undefined),
      controlNativeVideo: control,
      closeNativeVideo: vi.fn().mockResolvedValue(undefined),
      subscribeNativeVideoState: vi.fn(async (listener: (state: NativeVideoState) => void) => {
        surface.listener = listener;
        return () => undefined;
      }),
    } : {}),
  } as unknown as LibraryGateway;
  if (kind === "native video") {
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(new DOMRectReadOnly(0, 0, 640, 360) as DOMRect);
  }
  const view = render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <PresentationProvider>
        <KeyBindingsProvider>
          <MediaPlaybackProvider gateway={gateway}>
            <AudioPlayerStateProvider gateway={gateway}>
              <ReadPlayback />
              <ReaderProvider gateway={gateway}>
                <MediaSessionPage installationId="installation-1" gateway={gateway} onBack={vi.fn()} />
              </ReaderProvider>
              <MediaDock shownPlayer="installation-1" onOpenPlayer={vi.fn()} />
            </AudioPlayerStateProvider>
          </MediaPlaybackProvider>
        </KeyBindingsProvider>
      </PresentationProvider>
    </QueryClientProvider>,
  );
  const element = () => view.container.querySelector<HTMLMediaElement>(video ? "video" : "audio")!;
  if (kind === "native video") {
    await waitFor(() => expect(surface.listener).toBeTypeOf("function"), { timeout: PATIENCE_MS });
    await waitFor(async () => {
      await act(async () => surface.listener?.(nativeState(sessions.latest().id, true)));
      expect(playback!.positionSeconds).toBe(30);
    }, { timeout: PATIENCE_MS });
  } else {
    await waitFor(() => expect(element()?.getAttribute("src")).toBeTruthy(), { timeout: PATIENCE_MS });
    await playTo(element(), 30);
  }
  await waitFor(() => expect(playback!.positionSeconds).toBe(30), { timeout: PATIENCE_MS });
  await screen.findByRole("button", { name: /^Subtitles/ }, { timeout: PATIENCE_MS });

  let playing = true;
  const watch = (method: "play" | "pause") => {
    vi.mocked(HTMLMediaElement.prototype[method]).mockImplementation(function change(this: HTMLMediaElement) {
      playing = method === "play";
      Object.defineProperty(this, "paused", { configurable: true, writable: true, value: !playing });
      this.dispatchEvent(new Event(method));
      return Promise.resolve();
    });
  };
  watch("play");
  watch("pause");
  control.mockImplementation(async ({ command }: { command: string }) => {
    if (command === "play" || command === "pause") {
      playing = command === "play";
      surface.listener?.(nativeState(sessions.latest().id, playing));
    }
  });
  return {
    sessions,
    playing: () => playing,
    subtitles: () => video
      ? playback!.videoDisplay!.subtitleTrack
      : document.querySelector(".audio-subtitle-text")?.textContent ?? null,
  };
}

function nativeState(sessionId: string, playing: boolean): NativeVideoState {
  return {
    surfaceId: "surface-0",
    sessionId,
    ordinal: 0,
    kind: playing ? "playing" : "paused",
    positionSeconds: 30,
    durationSeconds: 60,
    paused: !playing,
    ended: false,
    readyState: 4,
    errorCode: null,
    subtitleTrack: null,
    actionOrdinal: null,
    fullscreen: false,
  };
}

function session(action: "play_audio" | "play_video"): MediaSession {
  const video = action === "play_video";
  return {
    id: "session-1",
    kind: "work",
    installationId: "installation-1",
    action,
    status: "active",
    repeatMode: "off",
    shuffle: false,
    items: [0, 1, 2].map((ordinal) => ({
      ordinal,
      installationId: "installation-1",
      workCode: null,
      relativePath: `made-up-${ordinal}.${video ? "mp4" : "mp3"}`,
      mediaType: video ? "video" : "audio",
      sizeBytes: 1024,
      discNumber: null,
      trackNumber: ordinal + 1,
      bonus: false,
    })),
    progress: { itemOrdinal: 0, positionMs: 0, durationMs: null, completed: false, updatedAt: "2026-12-24T00:00:00Z" },
    openedAt: "2026-12-24T00:00:00Z",
    updatedAt: "2026-12-24T00:00:00Z",
    endedAt: null,
    error: null,
  };
}
