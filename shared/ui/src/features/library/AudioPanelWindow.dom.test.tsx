// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { KeyBindingsProvider } from "../../preferences/KeyBindingsProvider";
import { PresentationProvider } from "../../preferences/PresentationProvider";
import { EMPTY_AUDIO_PANEL, type AudioPanelClient, type AudioPanelState } from "./audioPanel";
import { AudioPanelWindow } from "./AudioPanelWindow";
import { clickWithPointer } from "../../test/clickWithPointer";
import { VOLUME_STEP } from "./audioPlayer";
import { DEFAULT_SOUND_ROOM } from "./soundRoom";
import type { MediaSessionItem } from "./types";

afterEach(() => {
  cleanup();
  window.localStorage.clear();
});

function track(ordinal: number, name: string): MediaSessionItem {
  return {
    ordinal,
    installationId: "installation-1",
    workCode: null,
    relativePath: `mp3/${name}.mp3`,
    mediaType: "audio",
    sizeBytes: 1024,
    discNumber: null,
    trackNumber: ordinal + 1,
    bonus: false,
  };
}

const STATE: AudioPanelState = {
  ...EMPTY_AUDIO_PANEL,
  session: {
    sessionId: "media-audio",
    installationId: "installation-1",
    title: "Test voice work",
    artwork: null,
    cover: null,
    items: [track(0, "first"), track(1, "second")],
  },
  track: { ordinal: 0, playing: true, captions: true },
  position: { positionSeconds: 3, durationSeconds: 60, playbackRate: 1 },
  room: { available: true, settings: DEFAULT_SOUND_ROOM, sleepTimer: "off", sleepRemainingSeconds: null },
  text: {
    lines: [
      { startMs: 0, endMs: 2_000, rows: [{ text: "First line", lang: "en", small: false, reading: null }] },
      { startMs: 4_000, endMs: 6_000, rows: [{ text: "Second line", lang: "en", small: false, reading: null }] },
    ],
    otherVersion: false,
    pack: null,
    made: null,
    source: null,
    corrections: null,
  words: null,
  },
  line: 0,
};

function client() {
  let listener: ((patch: unknown) => void) | null = null;
  const fake = {
    subscribeAudioPanelState: vi.fn(async (next: (patch: unknown) => void) => {
      listener = next;
      return () => {
        listener = null;
      };
    }),
    sendAudioPanelCommand: vi.fn(),
    startMove: vi.fn(),
    startResize: vi.fn(),
    installationImageUrl: vi.fn((id: string, path: string) => `dla-media://localhost/installation/${id}/${path}`),
  } satisfies AudioPanelClient;
  return { fake, send: (patch: unknown) => act(() => listener?.(patch)) };
}

async function renderWindow(state: unknown = STATE) {
  const { fake, send } = client();
  const view = render(
    <PresentationProvider>
      <KeyBindingsProvider>
        <AudioPanelWindow client={fake} />
      </KeyBindingsProvider>
    </PresentationProvider>,
  );
  await waitFor(() => expect(fake.sendAudioPanelCommand).toHaveBeenCalledWith({ kind: "ready" }));
  send(state);
  return { fake, send, view };
}

describe("AudioPanelWindow", () => {
  it("asks for the state once it hears the main window, and shows nothing of a drawer before it", async () => {
    const { fake, send } = client();
    const view = render(
      <PresentationProvider>
        <KeyBindingsProvider>
          <AudioPanelWindow client={fake} />
        </KeyBindingsProvider>
      </PresentationProvider>,
    );

    expect(fake.sendAudioPanelCommand).not.toHaveBeenCalled();
    await waitFor(() => expect(fake.sendAudioPanelCommand).toHaveBeenCalledTimes(1));
    expect(view.container.querySelector(".audio-player-queue")).toBeNull();

    send({ ...STATE, unknown: "left out", line: 1 });

    expect(screen.getByText("Test voice work")).toBeTruthy();
    expect(screen.getAllByRole("tab").map((tab) => tab.textContent)).toEqual(["Tracks (2)", "Text", "Sound room"]);
  });

  it("sends what the listener does: a track, a line, a tab, a sound and docking", async () => {
    const { fake } = await renderWindow();

    fireEvent.click(screen.getByRole("button", { name: /second/ }));
    expect(fake.sendAudioPanelCommand).toHaveBeenLastCalledWith({ kind: "select", ordinal: 1 });

    fireEvent.click(screen.getByRole("tab", { name: "Text" }));
    expect(fake.sendAudioPanelCommand).toHaveBeenLastCalledWith({ kind: "tab", tab: "text" });
    const text = screen.getByRole("tabpanel", { name: "Text" });
    expect(within(text).getByRole("button", { name: /First line/ }).getAttribute("aria-current")).toBe("true");
    fireEvent.click(within(text).getByRole("button", { name: /Second line/ }));
    expect(fake.sendAudioPanelCommand).toHaveBeenLastCalledWith({ kind: "seekLine", startMs: 4_000 });

    fireEvent.click(screen.getByRole("tab", { name: "Sound room" }));
    const rain = screen.getByRole("switch", { name: "Soft rain" });
    fireEvent.click(rain);
    expect(fake.sendAudioPanelCommand).toHaveBeenLastCalledWith({ kind: "sound", sound: "softRain", change: { on: true } });
    expect(rain.getAttribute("aria-checked")).toBe("true");
    fireEvent.click(screen.getByRole("button", { name: "Equalizer: Off" }));
    fireEvent.click(screen.getByRole("radio", { name: "Warm voice" }));
    expect(fake.sendAudioPanelCommand)
      .toHaveBeenLastCalledWith({ kind: "equalizer", change: { kind: "choose", choice: "warmVoice" } });
    expect(screen.getByRole("button", { name: "Equalizer: Warm voice" })).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Dock panel" }));
    expect(fake.sendAudioPanelCommand).toHaveBeenLastCalledWith({ kind: "dock" });
  });

  it("keeps the keys of the audio page in this window, and the wheel over the header turns the volume", async () => {
    const { fake, send, view } = await renderWindow();

    fireEvent.keyDown(document.body, { key: " ", ctrlKey: true });
    expect(fake.sendAudioPanelCommand).toHaveBeenLastCalledWith({ kind: "playPause" });
    fireEvent.keyDown(document.body, { key: "ArrowRight", ctrlKey: true });
    expect(fake.sendAudioPanelCommand).toHaveBeenLastCalledWith({ kind: "step", direction: 1 });
    fireEvent.keyDown(document.body, { key: "c" });
    expect(fake.sendAudioPanelCommand).toHaveBeenLastCalledWith({ kind: "subtitles" });

    for (const [key, action, init] of [
      [" ", "PlayPause"], ["ArrowLeft", "SkipBack"], ["l", "SkipForward"], ["ArrowUp", "VolumeUp"], ["ArrowDown", "VolumeDown"],
      ["m", "Mute"], ["n", "Next"], ["p", "Previous"], ["r", "Shuffle"], ["L", "Repeat", { shiftKey: true }],
      ["+", "Faster"], ["-", "Slower"], ["=", "NormalSpeed"],
    ] as const) {
      fireEvent.keyDown(document.body, { key, ...init });
      expect(fake.sendAudioPanelCommand).toHaveBeenLastCalledWith({ kind: "playerKey", action });
    }
    fireEvent.keyDown(document.body, { key: "4" });
    expect(fake.sendAudioPanelCommand).toHaveBeenLastCalledWith({ kind: "seekTenth", tenth: 4 });
    const sent = fake.sendAudioPanelCommand.mock.calls.length;
    fireEvent.keyDown(document.body, { key: "f" });
    expect(fake.sendAudioPanelCommand).toHaveBeenCalledTimes(sent);

    fireEvent.wheel(view.container.querySelector(".audio-panel-window-header")!, { deltaY: -100 });
    expect(fake.sendAudioPanelCommand).toHaveBeenLastCalledWith({ kind: "volume", delta: VOLUME_STEP });

    send({ track: { ordinal: 0, playing: true, captions: false } });
    fake.sendAudioPanelCommand.mockClear();
    fireEvent.keyDown(document.body, { key: "c" });
    expect(fake.sendAudioPanelCommand).not.toHaveBeenCalled();

    fireEvent.keyDown(document.body, { key: "t" });
    expect(fake.sendAudioPanelCommand).toHaveBeenLastCalledWith({ kind: "dock" });
  });

  it("takes the keys right after one of its buttons is pressed with the pointer", async () => {
    const { fake } = await renderWindow();
    await clickWithPointer(screen.getByRole("tab", { name: "Sound room" }));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowRight", ctrlKey: true });
    expect(fake.sendAudioPanelCommand).toHaveBeenLastCalledWith({ kind: "step", direction: 1 });
  });

  it("moves by its header and resizes by its edges, as it has no frame of its own", async () => {
    const { fake, view } = await renderWindow();
    const header = view.container.querySelector<HTMLElement>(".audio-panel-window-header")!;

    fireEvent.mouseDown(header.querySelector("strong")!, { button: 0, detail: 1 });
    expect(fake.startMove).toHaveBeenCalledTimes(1);

    fireEvent.mouseDown(header, { button: 0, detail: 2 });
    fireEvent.mouseDown(header, { button: 2, detail: 1 });
    fireEvent.mouseDown(screen.getByRole("button", { name: "Dock panel" }), { button: 0, detail: 1 });
    expect(fake.startMove).toHaveBeenCalledTimes(1);

    const grips = [...view.container.querySelectorAll<HTMLElement>(".audio-panel-window-grip")];
    expect(grips.map((grip) => grip.dataset.edge)).toEqual([
      "north", "south", "east", "west", "northEast", "northWest", "southEast", "southWest",
    ]);
    fireEvent.mouseDown(grips[7]!, { button: 0 });
    fireEvent.mouseDown(grips[2]!, { button: 1 });
    expect(fake.startResize.mock.calls).toEqual([["southWest"]]);
    expect(fake.sendAudioPanelCommand).not.toHaveBeenCalledWith({ kind: "dock" });
  });

  it("shows the pin as the main window last said, and sends the change", async () => {
    const { fake, send } = await renderWindow();
    const pin = screen.getByRole("button", { name: "Always on top" });

    expect(pin.getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(pin);
    expect(fake.sendAudioPanelCommand).toHaveBeenLastCalledWith({ kind: "onTop", on: true });
    expect(pin.getAttribute("aria-pressed")).toBe("true");

    send({ onTop: false });
    expect(pin.getAttribute("aria-pressed")).toBe("false");
  });
});
