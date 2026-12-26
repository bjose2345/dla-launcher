// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PresentationProvider } from "../../preferences/PresentationProvider";
import { DEFAULT_VISUAL_COLOR, DEFAULT_VISUAL_STYLE } from "./audioVisual";
import { TrackWaveform, useWarmWaveforms } from "./TrackWaveform";
import type { AudioWaveform, LibraryGateway } from "./types";

const playback = vi.hoisted(() => ({
  now: {
    session: null as { id: string } | null,
    item: null as { ordinal: number } | null,
    durationSeconds: null as number | null,
    positionSeconds: 0,
    seek: () => undefined,
  },
}));

vi.mock("./MediaPlaybackProvider", () => ({ useMediaPlayback: () => playback.now }));

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  playback.now = { session: null, item: null, durationSeconds: null, positionSeconds: 0, seek: () => undefined };
});

function track(ordinal: number) {
  return { ordinal, installationId: "installation-1", relativePath: `mp3/${ordinal}.mp3` };
}

function Warm({ gateway, ordinals }: { gateway: Pick<LibraryGateway, "readAudioWaveform">; ordinals: number[] }) {
  useWarmWaveforms(gateway, "session-1", ordinals.map(track));
  return null;
}

describe("useWarmWaveforms", () => {
  it("reads the coming tracks one at a time, in order, and each only once", async () => {
    const finish: Array<(waveform: AudioWaveform) => void> = [];
    const readAudioWaveform = vi.fn(() => new Promise<AudioWaveform>((resolve) => { finish.push(resolve); }));
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const view = render(
      <QueryClientProvider client={client}>
        <Warm gateway={{ readAudioWaveform }} ordinals={[2, 3, 0]} />
      </QueryClientProvider>,
    );

    await waitFor(() => expect(readAudioWaveform).toHaveBeenCalledTimes(1));
    expect(readAudioWaveform).toHaveBeenLastCalledWith("session-1", 2, 256);

    finish[0]!({ peaks: [], durationMs: 1_000 });
    await waitFor(() => expect(readAudioWaveform).toHaveBeenCalledTimes(2));
    expect(readAudioWaveform).toHaveBeenLastCalledWith("session-1", 3, 256);

    view.rerender(
      <QueryClientProvider client={client}>
        <Warm gateway={{ readAudioWaveform }} ordinals={[3, 0, 2]} />
      </QueryClientProvider>,
    );
    finish[1]!({ peaks: [], durationMs: 1_000 });
    await waitFor(() => expect(readAudioWaveform).toHaveBeenCalledTimes(3));
    expect(readAudioWaveform).toHaveBeenLastCalledWith("session-1", 0, 256);

    finish[2]!({ peaks: [], durationMs: 1_000 });
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(readAudioWaveform).toHaveBeenCalledTimes(3);
  });
});

function renderWaveform(peaks = [0.2, 0.6]) {
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const gateway = { readAudioWaveform: vi.fn().mockResolvedValue({ peaks, durationMs: 90_000 }) };
  const page = () => (
    <QueryClientProvider client={client}>
      <PresentationProvider>
        <TrackWaveform
          gateway={gateway}
          sessionId="session-1"
          track={track(0)}
          resume={{
            installationId: "installation-1",
            action: "play_audio",
            relativePath: "mp3/first.mp3",
            positionMs: 30_000,
            durationMs: 90_000,
            completed: false,
            updatedAt: "2026-12-20T00:00:00Z",
          }}
          visualStyle={DEFAULT_VISUAL_STYLE}
          visualColor={DEFAULT_VISUAL_COLOR}
          coverColor={null}
          onStart={vi.fn()}
        />
      </PresentationProvider>
    </QueryClientProvider>
  );
  const view = render(page());
  return { ...view, again: () => view.rerender(page()) };
}

describe("TrackWaveform", () => {
  it("shows its own times while another track plays or nothing does", async () => {
    playback.now = { ...playback.now, session: { id: "session-1" }, item: { ordinal: 3 } };
    const view = renderWaveform();

    await waitFor(() => expect(view.container.querySelector(".track-waveform-times")?.textContent).toBe("0:301:30"));
  });

  it("leaves the time to the dock while its track is the one playing", async () => {
    playback.now = {
      ...playback.now,
      session: { id: "session-1" },
      item: { ordinal: 0 },
      durationSeconds: 90,
      positionSeconds: 42,
    };
    const view = renderWaveform();

    await waitFor(() => expect(screen.getByRole("slider").getAttribute("aria-valuetext")).toBe("0:42"));
    expect(view.container.querySelector(".track-waveform-times")).toBeNull();
  });

  it("fits the track's levels to the picture once, not on every tick", async () => {
    const peaks = [0.2, 0.6];
    const fitted = vi.spyOn(peaks, "slice");
    const at = (positionSeconds: number) => ({
      ...playback.now, session: { id: "session-1" }, item: { ordinal: 0 }, durationSeconds: 90, positionSeconds,
    });
    playback.now = at(1);
    const view = renderWaveform(peaks);
    await waitFor(() => expect(fitted).toHaveBeenCalled());
    const once = fitted.mock.calls.length;

    for (const seconds of [2, 3, 4]) {
      playback.now = at(seconds);
      view.again();
      expect(screen.getByRole("slider").getAttribute("aria-valuetext")).toBe(`0:0${seconds}`);
    }

    expect(fitted.mock.calls.length).toBe(once);
  });
});
