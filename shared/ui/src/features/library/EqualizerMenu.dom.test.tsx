// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { KeyBindingsProvider } from "../../preferences/KeyBindingsProvider";
import { PresentationProvider } from "../../preferences/PresentationProvider";
import { FakeAudioContext } from "../../test/fakeAudioContext";
import { AudioPlayerPanels } from "./AudioPlayerPage";
import { MediaDock } from "./MediaDock";
import { MediaPlaybackProvider, useMediaPlayback, type MediaPlaybackGateway } from "./MediaPlaybackProvider";
import type { MediaSession } from "./types";

const STORAGE_KEY = "dla.library.audio-sound-room";

beforeEach(() => {
  vi.stubGlobal("AudioContext", FakeAudioContext);
  vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => undefined);
  vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => undefined);
  vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue(undefined);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  window.localStorage.clear();
});

function session(): MediaSession {
  return {
    id: "media-1",
    kind: "work",
    installationId: "installation-1",
    action: "play_audio",
    status: "active",
    repeatMode: "off",
    shuffle: false,
    items: [{
      ordinal: 0,
      installationId: "installation-1",
      workCode: "RJ00000001",
      relativePath: "rain.mp3",
      mediaType: "audio",
      sizeBytes: 1024,
      discNumber: null,
      trackNumber: null,
      bonus: false,
    }],
    progress: { itemOrdinal: 0, positionMs: 0, durationMs: 60_000, completed: false, updatedAt: "2026-12-24T00:00:00Z" },
    openedAt: "2026-12-24T00:00:00Z",
    updatedAt: "2026-12-24T00:00:00Z",
    endedAt: null,
    error: null,
  };
}

function Open() {
  const { openWork } = useMediaPlayback();
  return <button type="button" onClick={() => void openWork("installation-1")}>Open</button>;
}

async function renderPlayer() {
  const opened = session();
  const gateway: MediaPlaybackGateway = {
    openMediaSession: vi.fn().mockResolvedValue(opened),
    openPersonalizedVoiceQueue: vi.fn(),
    closeMediaSession: vi.fn().mockResolvedValue(undefined),
    updateMediaProgress: vi.fn().mockResolvedValue(opened),
    updateMediaQueueSettings: vi.fn(),
    mediaAssetUrl: vi.fn().mockReturnValue("dla-media://localhost/media-1/0"),
    audioDelivery: "stream",
  };
  vi.stubGlobal("fetch", vi.fn().mockResolvedValue({ ok: true }));
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <PresentationProvider>
        <KeyBindingsProvider>
          <MediaPlaybackProvider gateway={gateway}>
            <Open />
            <AudioPlayerPanels items={opened.items} item={null} current={false} />
            <MediaDock shownPlayer={null} onOpenPlayer={() => undefined} />
          </MediaPlaybackProvider>
        </KeyBindingsProvider>
      </PresentationProvider>
    </QueryClientProvider>,
  );
  fireEvent.click(screen.getByRole("button", { name: "Open" }));
  await screen.findByRole("region", { name: "Now playing" });
}

const dock = () => within(screen.getByRole("region", { name: "Now playing" }));
const barButton = () => dock().getByRole("button", { name: /^Equalizer/ });
const radio = (name: string) => screen.getByRole("radio", { name });
const stored = () => JSON.parse(window.localStorage.getItem(STORAGE_KEY) ?? "{}").equalizer;

describe("equalizer in the player bar", () => {
  it("opens one radio group with Off, both groups and Custom, and stays open while presets are tried", async () => {
    await renderPlayer();
    expect(barButton().getAttribute("aria-label")).toBe("Equalizer: Off");
    expect(barButton().classList.contains("is-active")).toBe(false);

    fireEvent.click(barButton());

    const group = within(screen.getByRole("dialog", { name: "Equalizer" })).getByRole("radiogroup", { name: "Equalizer" });
    expect(within(group).getAllByRole("radio").map((choice) => choice.textContent)).toEqual([
      "Off", "Clear voice", "Warm voice", "Less hiss", "Night", "Full bass", "Full treble", "Full bass & treble",
      "Headphones", "Large hall", "Club", "Dance", "Custom…",
    ]);
    expect(within(screen.getByRole("group", { name: "For voices" })).getAllByRole("radio")).toHaveLength(4);
    expect(within(screen.getByRole("group", { name: "Classic" })).getAllByRole("radio")).toHaveLength(7);
    expect(radio("Off").getAttribute("aria-checked")).toBe("true");

    fireEvent.click(radio("Clear voice"));

    expect(radio("Clear voice").getAttribute("aria-checked")).toBe("true");
    expect(within(group).getAllByRole("radio").filter((choice) => choice.tabIndex === 0)).toEqual([radio("Clear voice")]);
    expect(barButton().getAttribute("aria-label")).toBe("Equalizer: Clear voice");
    expect(barButton().classList.contains("is-active")).toBe(true);
    expect(stored()).toEqual({ on: true, choice: "clearVoice", custom: null });

    fireEvent.click(radio("Off"));

    expect(barButton().classList.contains("is-active")).toBe(false);
    expect(stored()).toEqual({ on: false, choice: "clearVoice", custom: null });
  });

  it("moves and chooses with the arrow, Home and End keys", async () => {
    await renderPlayer();
    fireEvent.click(barButton(), { detail: 0 });
    expect(document.activeElement).toBe(radio("Off"));

    fireEvent.keyDown(radio("Off"), { key: "ArrowDown" });
    expect(document.activeElement).toBe(radio("Clear voice"));
    expect(stored().choice).toBe("clearVoice");

    fireEvent.keyDown(radio("Clear voice"), { key: "End" });
    expect(document.activeElement).toBe(radio("Custom…"));
    expect(screen.queryByRole("slider", { name: "1 kHz" })).toBeNull();

    fireEvent.keyDown(radio("Custom…"), { key: "ArrowDown" });
    expect(document.activeElement).toBe(radio("Off"));
    fireEvent.keyDown(radio("Off"), { key: "ArrowUp" });
    fireEvent.keyDown(radio("Custom…"), { key: "Home" });
    expect(radio("Off").getAttribute("aria-checked")).toBe("true");
  });

  it("opens ten named sliders behind Custom, keeps the curve and resets it", async () => {
    await renderPlayer();
    fireEvent.click(barButton());
    fireEvent.click(radio("Less hiss"));
    fireEvent.click(radio("Custom…"));

    const sliders = within(screen.getByRole("dialog")).getAllByRole("slider") as HTMLInputElement[];
    expect(sliders.map((slider) => slider.getAttribute("aria-label"))).toEqual([
      "31 Hz", "62 Hz", "125 Hz", "250 Hz", "500 Hz", "1 kHz", "2 kHz", "4 kHz", "8 kHz", "16 kHz",
    ]);
    expect(sliders.map((slider) => Number(slider.value))).toEqual([0, 0, 0, 0, 0, 0, -1, -3, -6, -6]);
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Back" }));

    fireEvent.change(sliders[5]!, { target: { value: "3" } });
    expect(sliders[5]!.getAttribute("aria-valuetext")).toBe("+3 dB");
    expect(stored()).toEqual({ on: true, choice: "custom", custom: [0, 0, 0, 0, 0, 3, -1, -3, -6, -6] });

    fireEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(document.activeElement).toBe(radio("Custom…"));
    fireEvent.click(radio("Club"));
    fireEvent.click(radio("Custom…"));
    expect((screen.getByRole("slider", { name: "1 kHz" }) as HTMLInputElement).value).toBe("3");

    fireEvent.click(screen.getByRole("button", { name: "Reset" }));
    expect(stored()).toEqual({ on: true, choice: "custom", custom: Array(10).fill(0) });
    expect(screen.getByRole("slider", { name: "8 kHz" }).getAttribute("aria-valuetext")).toBe("0 dB");
  });

  it("closes with Escape from the list and from the sliders, and gives the focus back", async () => {
    await renderPlayer();
    fireEvent.click(barButton(), { detail: 0 });
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(barButton());

    fireEvent.click(barButton());
    fireEvent.click(radio("Custom…"));
    screen.getByRole("slider", { name: "4 kHz" }).focus();
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(barButton());
  });

  it("is named in the Sound room, where a line opens the same choices", async () => {
    await renderPlayer();
    fireEvent.click(screen.getByRole("tab", { name: "Sound room" }));
    const panel = within(screen.getByRole("tabpanel"));
    fireEvent.click(panel.getByRole("button", { name: "Equalizer: Off" }));
    fireEvent.click(radio("Night"));

    expect(panel.getByRole("button", { name: "Equalizer: Night" })).toBeTruthy();
    expect(barButton().getAttribute("aria-label")).toBe("Equalizer: Night");
    expect(document.querySelector(".audio-player-tab-dot")).not.toBeNull();
  });

  it("is greyed out without Web Audio", async () => {
    vi.stubGlobal("AudioContext", undefined);
    await renderPlayer();

    await waitFor(() => expect((barButton() as HTMLButtonElement).disabled).toBe(true));
  });
});
