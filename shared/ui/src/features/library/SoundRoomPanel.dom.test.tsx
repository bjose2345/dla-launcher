// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { KeyBindingsProvider } from "../../preferences/KeyBindingsProvider";
import { PresentationProvider } from "../../preferences/PresentationProvider";
import { FakeAudioContext } from "../../test/fakeAudioContext";
import { AudioPlayerPanels } from "./AudioPlayerPage";
import { MediaPlaybackProvider, type MediaPlaybackGateway } from "./MediaPlaybackProvider";
import type { MediaSessionItem } from "./types";

const STORAGE_KEY = "dla.library.audio-sound-room";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  window.localStorage.clear();
});

function track(ordinal: number, name: string): MediaSessionItem {
  return {
    ordinal,
    installationId: "installation-audio",
    workCode: "RJ00000110",
    relativePath: `mp3/${name}.mp3`,
    mediaType: "audio",
    sizeBytes: 1024,
    discNumber: null,
    trackNumber: ordinal + 1,
    bonus: false,
  };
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

function renderPanels() {
  const AudioContext = vi.fn(function AudioContextMock() {
    return new FakeAudioContext();
  });
  vi.stubGlobal("AudioContext", AudioContext);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <PresentationProvider>
        <KeyBindingsProvider>
          <MediaPlaybackProvider gateway={gateway()}>
            <AudioPlayerPanels items={[track(0, "first"), track(1, "second")]} item={null} current={false} />
          </MediaPlaybackProvider>
        </KeyBindingsProvider>
      </PresentationProvider>
    </QueryClientProvider>,
  );
  return { AudioContext };
}

function stored() {
  return JSON.parse(window.localStorage.getItem(STORAGE_KEY) ?? "{}");
}

describe("audio player panels", () => {
  it("opens on the track list and switches to the sound room as real tabs", () => {
    renderPanels();
    const tracks = screen.getByRole("tab", { name: "Tracks (2)" });
    const room = screen.getByRole("tab", { name: "Sound room" });

    expect(tracks.getAttribute("aria-selected")).toBe("true");
    expect(room.getAttribute("tabindex")).toBe("-1");
    expect(within(screen.getByRole("tabpanel")).getByText("first.mp3")).toBeTruthy();

    fireEvent.click(room);

    expect(room.getAttribute("aria-selected")).toBe("true");
    expect(tracks.getAttribute("tabindex")).toBe("-1");
    const panel = screen.getByRole("tabpanel", { name: "Sound room" });
    expect(panel.getAttribute("id")).toBe(room.getAttribute("aria-controls"));
    expect(within(panel).getByRole("heading", { name: "Background sounds" })).toBeTruthy();
    expect(within(panel).getByRole("heading", { name: "Voice" })).toBeTruthy();
    expect(within(panel).getByRole("heading", { name: "Sleep timer" })).toBeTruthy();
    expect(screen.queryByText("first.mp3")).toBeNull();
  });

  it("moves between the tabs with the arrow, Home and End keys", () => {
    renderPanels();
    const tracks = screen.getByRole("tab", { name: "Tracks (2)" });
    const room = screen.getByRole("tab", { name: "Sound room" });

    tracks.focus();
    fireEvent.keyDown(tracks, { key: "ArrowRight" });
    expect(room.getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(room);

    fireEvent.keyDown(room, { key: "ArrowRight" });
    expect(document.activeElement).toBe(tracks);

    fireEvent.keyDown(tracks, { key: "End" });
    expect(document.activeElement).toBe(room);

    fireEvent.keyDown(room, { key: "Home" });
    expect(tracks.getAttribute("aria-selected")).toBe("true");
  });

  it("changes and keeps the settings from named switches and sliders", () => {
    const { AudioContext } = renderPanels();
    fireEvent.click(screen.getByRole("tab", { name: "Sound room" }));
    const rain = screen.getByRole("switch", { name: "Rain on the window" });

    expect(rain.getAttribute("aria-checked")).toBe("false");
    expect(document.querySelector(".audio-player-tab-dot")).toBeNull();

    fireEvent.click(rain);
    fireEvent.change(screen.getByRole("slider", { name: "Rain on the window volume" }), { target: { value: "0.8" } });
    fireEvent.change(screen.getByRole("slider", { name: "Balance" }), { target: { value: "-0.5" } });
    fireEvent.change(screen.getByRole("slider", { name: "Tone" }), { target: { value: "0.25" } });

    expect(rain.getAttribute("aria-checked")).toBe("true");
    expect(screen.getByRole("slider", { name: "Rain on the window volume" }).getAttribute("aria-valuetext")).toBe("80%");
    expect(screen.getByRole("slider", { name: "Balance" }).getAttribute("aria-valuetext")).toBe("50% left");
    expect(screen.getByRole("slider", { name: "Tone" }).getAttribute("aria-valuetext")).toBe("25% brighter");
    expect(document.querySelector(".audio-player-tab-dot")).not.toBeNull();
    expect(stored()).toEqual({
      sounds: {
        softRain: { on: false, volume: 0.5 },
        windowRain: { on: true, volume: 0.8 },
        heavyRain: { on: false, volume: 0.5 },
        breeze: { on: false, volume: 0.5 },
        gusts: { on: false, volume: 0.5 },
        whiteNoise: { on: false, volume: 0.5 },
        deepNoise: { on: false, volume: 0.5 },
      },
      balance: -0.5,
      tone: 0.25,
      equalizer: { on: false, choice: null, custom: null },
    });
    // Nothing plays, so nothing needs the graph yet.
    expect(AudioContext).not.toHaveBeenCalled();

    fireEvent.change(screen.getByRole("slider", { name: "Balance" }), { target: { value: "0" } });
    expect(screen.getByRole("slider", { name: "Balance" }).getAttribute("aria-valuetext")).toBe("Center");
  });

  it("lists the seven background sounds in three named groups, every sound off", () => {
    renderPanels();
    fireEvent.click(screen.getByRole("tab", { name: "Sound room" }));

    const groups = ["Rain", "Wind", "Noise"].map((name) => screen.getByRole("group", { name }));
    const names = (group: HTMLElement) => within(group).getAllByRole("switch")
      .map((control) => document.querySelector(`label[for="${control.id}"]`)?.textContent);
    expect(groups.map(names)).toEqual([
      ["Soft rain", "Rain on the window", "Heavy rain"],
      ["Breeze", "Gusts"],
      ["White noise", "Deep noise"],
    ]);
    for (const group of groups) {
      for (const control of within(group).getAllByRole("switch")) expect(control.getAttribute("aria-checked")).toBe("false");
      expect(within(group).getAllByRole("slider")).toHaveLength(within(group).getAllByRole("switch").length);
    }
  });

  it("shows the time left of a sleep timer and lets it be turned off", () => {
    renderPanels();
    fireEvent.click(screen.getByRole("tab", { name: "Sound room" }));
    const chips = within(screen.getByRole("group", { name: "Sleep timer" }));

    expect(chips.getByRole("button", { name: "Off" }).getAttribute("aria-pressed")).toBe("true");
    expect(chips.getAllByRole("button").map((chip) => chip.textContent))
      .toEqual(["Off", "15 min", "30 min", "60 min", "End of track"]);

    fireEvent.click(chips.getByRole("button", { name: "15 min" }));
    expect(screen.getByText("Pauses in 15:00")).toBeTruthy();
    expect(chips.getByRole("button", { name: "15 min" }).getAttribute("aria-pressed")).toBe("true");
    expect(document.querySelector(".audio-player-tab-dot")).not.toBeNull();

    fireEvent.click(chips.getByRole("button", { name: "60 min" }));
    expect(screen.getByText("Pauses in 1:00:00")).toBeTruthy();

    fireEvent.click(chips.getByRole("button", { name: "Off" }));
    expect(screen.queryByText(/Pauses in/)).toBeNull();
    expect(stored()).toEqual({});
  });

  it("keeps the sleep timer and says the rest is not available without Web Audio", () => {
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    vi.stubGlobal("AudioContext", undefined);
    render(
      <QueryClientProvider client={client}>
        <PresentationProvider>
          <KeyBindingsProvider>
            <MediaPlaybackProvider gateway={gateway()}>
              <AudioPlayerPanels items={[]} item={null} current={false} />
            </MediaPlaybackProvider>
          </KeyBindingsProvider>
        </PresentationProvider>
      </QueryClientProvider>,
    );
    fireEvent.click(screen.getByRole("tab", { name: "Sound room" }));

    expect(screen.getByText("Background sounds and voice settings are not available on this system.")).toBeTruthy();
    expect((screen.getByRole("switch", { name: "Gusts" }) as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByRole("switch", { name: "Deep noise" }) as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByRole("slider", { name: "Tone" }) as HTMLInputElement).disabled).toBe(true);
    expect((screen.getByRole("button", { name: "30 min" }) as HTMLButtonElement).disabled).toBe(false);
  });
});
